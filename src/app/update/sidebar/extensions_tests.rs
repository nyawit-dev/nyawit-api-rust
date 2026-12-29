use super::*;

fn app() -> (
    AppState,
    crate::test_support::TempDir,
    std::sync::MutexGuard<'static, ()>,
) {
    let guard = crate::ui::theme::contrast_tests::EXTENSION_THEME_TEST_MUTEX
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let dir = crate::test_support::TempDir::new("extensions");
    let mut state = crate::app::boot::load(dir.path().to_path_buf());
    state.extension_ui.catalogs.put(ext_ui::fixture_catalog());
    (state, dir, guard)
}

const IMPORTER: &str = "acme.importer-postman-plus";
const JWT: &str = "community.auth-jwt-helper";

#[test]
fn a_pending_confirmation_is_exclusive_and_never_leaks_across_selections() {
    let (mut state, _dir, _theme_guard) = app();
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionVersionChosen(
            IMPORTER.into(),
            nyawit_extensions::Version::new(1, 4, 0),
        ),
    );
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionInstallAsked(IMPORTER.into()),
    );
    let pending = state.sidebar.extension_confirm.clone();
    assert!(matches!(
        pending,
        Some(ExtConfirm::Plan { ref plan, .. }) if plan.id == IMPORTER
    ));

    // Every other mutation is refused while it is open: the
    // confirmation is neither replaced nor undermined.
    for msg in [
        SidebarMsg::ExtensionVersionChosen(JWT.into(), nyawit_extensions::Version::new(1, 0, 0)),
        SidebarMsg::ExtensionInstallAsked(JWT.into()),
        SidebarMsg::ExtensionUninstallAsked(IMPORTER.into()),
        SidebarMsg::ExtensionPinToggled(IMPORTER.into()),
        SidebarMsg::ExtensionRollback(IMPORTER.into()),
        SidebarMsg::ExtensionToggled(nyawit_extensions::EXAMPLE_AUTH_ID.into()),
        SidebarMsg::ExtensionStoreRemoveAsked("my-store".into()),
        SidebarMsg::ExtensionStoreToggled(nyawit_extensions::OFFICIAL_STORE_ID.into()),
    ] {
        let _ = handle(&mut state, msg);
        assert_eq!(
            state.sidebar.extension_confirm, pending,
            "the pending confirmation survived"
        );
        assert!(state.sidebar.extension_notice.is_some());
    }
    assert!(
        state.extension_ui.installed(IMPORTER).is_none(),
        "nothing was installed under the dialog"
    );
    assert!(
        state
            .extension_ui
            .store(nyawit_extensions::OFFICIAL_STORE_ID)
            .expect("official store")
            .enabled,
        "the store was not toggled under the dialog"
    );

    // Selecting another extension abandons the confirmation
    // and the version choice; coming back does not revive
    // either.
    let _ = handle(&mut state, SidebarMsg::ExtensionSelected(JWT.into()));
    assert!(state.sidebar.extension_confirm.is_none());
    assert!(state.sidebar.extension_version_choice.is_none());
    let _ = handle(&mut state, SidebarMsg::ExtensionSelected(IMPORTER.into()));
    assert!(state.sidebar.extension_confirm.is_none());
    // And installing now uses the latest version, not the
    // v1.4.0 choice that leaked from the earlier selection.
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionInstallAsked(IMPORTER.into()),
    );
    assert!(matches!(
        state.sidebar.extension_confirm,
        Some(ExtConfirm::Plan { ref plan, .. })
            if plan.version == nyawit_extensions::Version::new(2, 1, 0)
    ));
}

#[test]
fn switching_the_example_auth_on_asks_before_it_grants() {
    let (mut state, _dir, _theme_guard) = app();
    let id = nyawit_extensions::EXAMPLE_AUTH_ID;
    let sample = ext_ui::builtin(id).expect("sample in catalog");

    // One click: nothing enabled, nothing granted, an
    // approval open in the detail instead.
    let _ = handle(&mut state, SidebarMsg::ExtensionToggled(id.into()));
    assert!(!ext_ui::is_enabled(
        &state.extension_enabled,
        &state.extension_grants,
        sample
    ));
    assert!(!state.extension_grants.contains_key(id));
    assert!(matches!(
        state.sidebar.extension_confirm,
        Some(ExtConfirm::BuiltinGrant { ref permissions, .. })
            if permissions == &ext_ui::declared_permissions(sample)
    ));
    assert_eq!(state.sidebar.extension_selected.as_deref(), Some(id));

    // Cancelling grants nothing either.
    let _ = handle(&mut state, SidebarMsg::ExtensionConfirmCancelled);
    assert!(!ext_ui::example_auth_enabled(
        &state.extension_enabled,
        &state.extension_grants
    ));
    assert!(state.extension_grants.is_empty());

    // Ask again and confirm: now, and only now, the grant.
    let _ = handle(&mut state, SidebarMsg::ExtensionToggled(id.into()));
    let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
    assert!(ext_ui::example_auth_enabled(
        &state.extension_enabled,
        &state.extension_grants
    ));
    assert_eq!(
        state.extension_grants.get(id),
        Some(&ext_ui::declared_permissions(sample))
    );

    // Switching off stays one click and revokes.
    let _ = handle(&mut state, SidebarMsg::ExtensionToggled(id.into()));
    assert!(!ext_ui::example_auth_enabled(
        &state.extension_enabled,
        &state.extension_grants
    ));
    assert!(state.extension_grants.is_empty());
    assert!(state.sidebar.extension_confirm.is_none());

    // Re-approval after a changed set is the same two steps.
    state.extension_enabled.insert(id.into(), true);
    state
        .extension_grants
        .insert(id.into(), vec!["auth.sign".into()]);
    assert!(ext_ui::needs_reapproval(
        &state.extension_enabled,
        &state.extension_grants,
        sample
    ));
    let _ = handle(&mut state, SidebarMsg::ExtensionToggled(id.into()));
    assert_eq!(
        state.extension_grants.get(id).map(Vec::as_slice),
        Some(["auth.sign".to_owned()].as_slice()),
        "the click alone did not re-grant"
    );
    let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
    assert!(ext_ui::example_auth_enabled(
        &state.extension_enabled,
        &state.extension_grants
    ));
}

#[test]
fn uninstall_and_store_removal_re_ask_when_their_facts_move() {
    let (mut state, _dir, _theme_guard) = app();
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionInstallAsked(IMPORTER.into()),
    );
    let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
    assert!(state.extension_ui.installed(IMPORTER).is_some());
    // The archive lands; until it does, uninstall is refused
    // (it would orphan the payload), so finish it first.
    download_ready(&mut state, Ok((IMPORTER.to_owned(), "Importer".to_owned())));
    assert!(!state.extension_ui.extension_busy(IMPORTER));

    // Ask to uninstall, then the record moves (pinned behind
    // the dialog's back): confirming re-asks, removes
    // nothing.
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionUninstallAsked(IMPORTER.into()),
    );
    state.extension_ui.toggle_pin(IMPORTER).expect("pin moves");
    let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
    assert!(
        state.extension_ui.installed(IMPORTER).is_some(),
        "not removed on stale facts"
    );
    assert!(matches!(
        state.sidebar.extension_confirm,
        Some(ExtConfirm::Uninstall { .. })
    ));
    let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
    assert!(state.extension_ui.installed(IMPORTER).is_none());

    // Same for removing a store whose installed-from count
    // moves under the dialog.
    let store_id = state
        .extension_ui
        .add_store("My Store", "https://example.com/store")
        .expect("custom store");
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionStoreRemoveAsked(store_id.clone()),
    );
    let record = nyawit_extensions::InstalledExtension {
        id: "ghost.extension".to_owned(),
        name: "Ghost".to_owned(),
        kind: nyawit_extensions::ExtensionKind::Component,
        version: nyawit_extensions::Version::new(1, 0, 0),
        source: nyawit_extensions::InstallSource::Store {
            store_id: store_id.clone(),
            store_kind: nyawit_extensions::StoreKind::Custom,
        },
        enabled: true,
        granted_permissions: Vec::new(),
        granted_capabilities: Vec::new(),
        pinned_version: None,
        previous_version: None,
        checksum_sha256: None,
        installed_at_unix: None,
    };
    state
        .extension_ui
        .installed
        .register(record)
        .expect("ghost record");
    let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
    assert!(
        state.extension_ui.store(&store_id).is_some(),
        "store not removed on stale facts"
    );
    assert!(matches!(
        state.sidebar.extension_confirm,
        Some(ExtConfirm::RemoveStore {
            installed_from: 1,
            ..
        })
    ));
    let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
    assert!(state.extension_ui.store(&store_id).is_none());
    assert!(
        state.extension_ui.installed("ghost.extension").is_some(),
        "its installs stay installed"
    );
}

#[test]
fn installed_switches_toggle_and_example_auth_syncs_the_signer() {
    let (mut state, _dir, _theme_guard) = app();
    // Place the real example-auth payload on disk so payload
    // health checks pass (mirroring a downloaded default).
    let auth_dir = state
        .data_dir
        .join("extensions")
        .join(nyawit_extensions::EXAMPLE_AUTH_ID);
    std::fs::create_dir_all(&auth_dir).expect("auth dir");
    std::fs::write(
        auth_dir.join("extension.toml"),
        include_str!(
            "../../../../crates/nyawit-extensions/examples/extensions/example-auth/extension.toml"
        ),
    )
    .expect("auth manifest");
    std::fs::write(
        auth_dir.join("example_auth.wasm"),
        nyawit_extensions::example_auth_wasm(),
    )
    .expect("auth wasm");
    // Defaults land enabled with their declared grants, and
    // the example-auth signer is on from the start.
    let manifests = vec![
        nyawit_extensions::Manifest::from_toml(
            "id = \"dev.nyawit.snippets-basic\"\nname = \"Basic Snippets\"\nversion = \"0.1.0\"\napi-version = \"0.4.0\"\nkind = \"snippets\"\ndescription = \"Snippet.\"\nauthor = \"Nyawit Dev\"\nlicense = \"GPL-3.0-or-later\"\npermissions = []\n",
        )
        .expect("snippet manifest"),
        nyawit_extensions::example_auth_manifest(),
    ];
    defaults_ready(&mut state, Ok(Box::new((None, manifests))));
    let snippets = nyawit_extensions::SNIPPETS_BASIC_ID;
    assert!(
        state
            .extension_ui
            .installed(snippets)
            .expect("record")
            .enabled
    );
    assert!(ext_ui::example_auth_enabled(
        &state.extension_enabled,
        &state.extension_grants
    ));

    // The snippet switch flips the persisted record both ways.
    let _ = handle(&mut state, SidebarMsg::ExtensionToggled(snippets.into()));
    assert!(
        !state
            .extension_ui
            .installed(snippets)
            .expect("record")
            .enabled
    );
    let _ = handle(&mut state, SidebarMsg::ExtensionToggled(snippets.into()));
    assert!(
        state
            .extension_ui
            .installed(snippets)
            .expect("record")
            .enabled
    );

    // The example-auth switch drives the signer grant.
    let auth = nyawit_extensions::EXAMPLE_AUTH_ID;
    let _ = handle(&mut state, SidebarMsg::ExtensionToggled(auth.into()));
    assert!(!state.extension_ui.installed(auth).expect("record").enabled);
    assert!(!ext_ui::example_auth_enabled(
        &state.extension_enabled,
        &state.extension_grants
    ));
    let _ = handle(&mut state, SidebarMsg::ExtensionToggled(auth.into()));
    assert!(state.extension_ui.installed(auth).expect("record").enabled);
    assert!(ext_ui::example_auth_enabled(
        &state.extension_enabled,
        &state.extension_grants
    ));

    // Safe mode forces example-auth off, and re-syncing does
    // not re-enable it until safe mode exits.
    let _ = handle(&mut state, SidebarMsg::ExtensionSafeModeToggled);
    assert!(state.extension_ui.installed.safe_mode());
    assert!(!ext_ui::example_auth_enabled(
        &state.extension_enabled,
        &state.extension_grants
    ));
    let auth_record = state.extension_ui.installed(auth).cloned();
    ext_ui::sync_example_auth_maps(
        &mut state.extension_enabled,
        &mut state.extension_grants,
        auth_record.as_ref(),
        true,
        true,
    );
    assert!(!ext_ui::example_auth_enabled(
        &state.extension_enabled,
        &state.extension_grants
    ));
    let _ = handle(&mut state, SidebarMsg::ExtensionSafeModeToggled);
    assert!(!state.extension_ui.installed.safe_mode());
    assert!(ext_ui::example_auth_enabled(
        &state.extension_enabled,
        &state.extension_grants
    ));

    // Corrupting the payload on disk forces example-auth off
    // when toggled / re-synced.
    std::fs::write(auth_dir.join("example_auth.wasm"), b"not wasm").expect("break wasm");
    let _ = refresh_health(&mut state);
    let auth_record = state.extension_ui.installed(auth).cloned();
    let healthy = !state.extension_ui.corrupt.contains_key(auth);
    assert!(!healthy);
    ext_ui::sync_example_auth_maps(
        &mut state.extension_enabled,
        &mut state.extension_grants,
        auth_record.as_ref(),
        false,
        healthy,
    );
    assert!(!ext_ui::example_auth_enabled(
        &state.extension_enabled,
        &state.extension_grants
    ));

    // A default the user uninstalled (tombstone override) is
    // not restored from disk by the defaults pass.
    state
        .extension_ui
        .installed
        .uninstall(snippets)
        .expect("uninstall snippet pack");
    state.extension_enabled.insert(snippets.to_owned(), false);
    let manifest = nyawit_extensions::Manifest::from_toml(
        "id = \"dev.nyawit.snippets-basic\"\nname = \"Basic Snippets\"\nversion = \"0.1.0\"\napi-version = \"0.4.0\"\nkind = \"snippets\"\ndescription = \"Snippet.\"\nauthor = \"Nyawit Dev\"\nlicense = \"GPL-3.0-or-later\"\npermissions = []\n",
    )
    .expect("snippet manifest");
    defaults_ready(&mut state, Ok(Box::new((None, vec![manifest]))));
    assert!(state.extension_ui.installed(snippets).is_none());
}

#[test]
fn safe_mode_registers_no_defaults_and_enables_nothing() {
    let (mut state, _dir, _theme_guard) = app();
    state.extension_ui.installed.enter_safe_mode();
    // A defaults payload arriving while safe mode is on (the
    // download started before, or was raced) must not register
    // or enable any default extension.
    let manifests = vec![
        nyawit_extensions::Manifest::from_toml(
            "id = \"dev.nyawit.snippets-basic\"\nname = \"Basic Snippets\"\nversion = \"0.1.0\"\napi-version = \"0.4.0\"\nkind = \"snippets\"\ndescription = \"Snippet.\"\nauthor = \"Nyawit Dev\"\nlicense = \"GPL-3.0-or-later\"\npermissions = []\n",
        )
        .expect("snippet manifest"),
        nyawit_extensions::example_auth_manifest(),
    ];
    defaults_ready(&mut state, Ok(Box::new((None, manifests))));
    assert!(
        state
            .extension_ui
            .installed(nyawit_extensions::SNIPPETS_BASIC_ID)
            .is_none(),
        "no default registered in safe mode"
    );
    assert!(
        state
            .extension_ui
            .installed(nyawit_extensions::EXAMPLE_AUTH_ID)
            .is_none(),
        "example-auth default not registered in safe mode"
    );
    assert!(
        state
            .sidebar
            .extension_notice
            .as_deref()
            .is_some_and(|notice| notice.contains("Safe mode")),
        "the skip is visible: {:?}",
        state.sidebar.extension_notice
    );
    // And nothing already installed is effectively enabled.
    for record in state.extension_ui.installed.extensions() {
        assert!(
            !state.extension_ui.installed.effective_enabled(&record.id),
            "{} enabled in safe mode",
            record.id
        );
    }
}

/// Write one default data pack (manifest + payload) under the
/// state's extensions dir and register it enabled, as the
/// defaults download does.
fn install_data_pack(
    state: &mut AppState,
    id: &str,
    name: &str,
    kind: &str,
    payload_file: &str,
    payload: &str,
) {
    let dir = state.data_dir.join("extensions").join(id);
    std::fs::create_dir_all(&dir).expect("pack dir");
    std::fs::write(
        dir.join("extension.toml"),
        format!(
            "id = \"{id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\napi-version = \"0.4.0\"\nkind = \"{kind}\"\ndescription = \"Package.\"\nauthor = \"Nyawit Dev\"\nlicense = \"GPL-3.0-or-later\"\npermissions = []\n"
        ),
    )
    .expect("manifest");
    std::fs::write(dir.join(payload_file), payload).expect("payload");
    let manifest = nyawit_extensions::Manifest::from_path(&dir.join("extension.toml"))
        .expect("manifest parses");
    state
        .extension_ui
        .installed
        .register(nyawit_extensions::InstalledExtension {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            kind: manifest.kind,
            version: nyawit_extensions::Version::new(0, 1, 0),
            source: nyawit_extensions::InstallSource::Store {
                store_id: nyawit_extensions::OFFICIAL_STORE_ID.to_owned(),
                store_kind: nyawit_extensions::StoreKind::Official,
            },
            enabled: true,
            granted_permissions: Vec::new(),
            granted_capabilities: Vec::new(),
            pinned_version: None,
            previous_version: None,
            checksum_sha256: None,
            installed_at_unix: None,
        })
        .expect("register pack");
}

#[test]
fn theme_and_icon_defaults_apply_and_toggle() {
    let (mut state, _dir, _theme_guard) = app();
    install_data_pack(
        &mut state,
        nyawit_extensions::THEME_FOREST_ID,
        "Forest",
        "theme",
        "theme.json",
        r##"{"dark":true,"colors":{"background":"#101a12","surface":"#18241a","surface_variant":"#22301f","primary":"#7fb069","text":"#e6f0e4","text_muted":"#9db89a"}}"##,
    );
    install_data_pack(
        &mut state,
        nyawit_extensions::THEME_DAYLIGHT_ID,
        "Daylight",
        "theme",
        "theme.json",
        r##"{"dark":false,"colors":{"background":"#f6f8f3","surface":"#ffffff","surface_variant":"#e7eee1","primary":"#3d7a34","text":"#1b261a","text_muted":"#5c6e5a"}}"##,
    );
    install_data_pack(
        &mut state,
        nyawit_extensions::ICONS_BASIC_ID,
        "Basic Icons",
        "icons",
        "icons.json",
        r#"{"view_box":"0 0 24 24","icons":[{"name":"folder","path":"M3 5a2 2 0 0 1 2-2h4l2 2h8z"}]}"#,
    );

    // Defaults enabled: both Forest AND Daylight stay enabled so all variants
    // appear in Settings -> Appearance -> Theme; Forest wins initially.
    assert!(apply_data_extensions(&mut state, None).is_none());
    assert_eq!(
        crate::ui::theme::Palette::extension_theme_id().as_deref(),
        Some(nyawit_extensions::THEME_FOREST_ID)
    );
    assert!(state.tokens().dark);
    assert!(
        state
            .extension_ui
            .installed(nyawit_extensions::THEME_DAYLIGHT_ID)
            .expect("daylight theme record")
            .enabled,
        "theme packs stay enabled simultaneously so Settings -> Appearance lists every variant"
    );
    assert_eq!(state.extension_ui.available_themes.len(), 2);
    assert_eq!(
        crate::ui::icons::extension_icons_id().as_deref(),
        Some(nyawit_extensions::ICONS_BASIC_ID)
    );

    // Enable != Select (VS Code style): toggling Daylight off disables Daylight
    // while Forest stays enabled and active; re-enabling Daylight keeps Forest
    // active until the user selects Daylight in Settings -> Appearance.
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionToggled(nyawit_extensions::THEME_DAYLIGHT_ID.into()),
    );
    assert!(
        !state
            .extension_ui
            .installed(nyawit_extensions::THEME_DAYLIGHT_ID)
            .expect("daylight theme record")
            .enabled
    );
    assert_eq!(
        crate::ui::theme::Palette::extension_theme_id().as_deref(),
        Some(nyawit_extensions::THEME_FOREST_ID)
    );
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionToggled(nyawit_extensions::THEME_DAYLIGHT_ID.into()),
    );
    assert!(
        state
            .extension_ui
            .installed(nyawit_extensions::THEME_DAYLIGHT_ID)
            .expect("daylight theme re-enabled")
            .enabled
    );
    assert_eq!(
        crate::ui::theme::Palette::extension_theme_id().as_deref(),
        Some(nyawit_extensions::THEME_FOREST_ID),
        "enabling a second theme extension must not hijack the active theme"
    );

    // Selecting Daylight in Settings -> Appearance switches to it while Forest
    // stays enabled.
    let _ = crate::app::update::settings::handle(
        &mut state,
        crate::message::SettingsMsg::ExtensionThemeSelected {
            extension_id: nyawit_extensions::THEME_DAYLIGHT_ID.into(),
            path: "theme.json".into(),
        },
    );
    assert_eq!(
        crate::ui::theme::Palette::extension_theme_id().as_deref(),
        Some(nyawit_extensions::THEME_DAYLIGHT_ID)
    );
    assert!(!state.tokens().dark);

    // Switching Daylight off falls back to Forest (still enabled); switching Forest
    // off returns to the built-in theme. The icon pack toggles the same way.
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionToggled(nyawit_extensions::THEME_DAYLIGHT_ID.into()),
    );
    assert_eq!(
        crate::ui::theme::Palette::extension_theme_id().as_deref(),
        Some(nyawit_extensions::THEME_FOREST_ID)
    );
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionToggled(nyawit_extensions::THEME_FOREST_ID.into()),
    );
    assert_eq!(crate::ui::theme::Palette::extension_theme_id(), None);
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionToggled(nyawit_extensions::ICONS_BASIC_ID.into()),
    );
    assert_eq!(crate::ui::icons::extension_icons_id(), None);

    // A theme whose payload vanished cannot switch on: the
    // switch reverts and the notice says why.
    std::fs::remove_file(
        state
            .data_dir
            .join("extensions")
            .join(nyawit_extensions::THEME_FOREST_ID)
            .join("theme.json"),
    )
    .expect("remove payload");
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionToggled(nyawit_extensions::THEME_FOREST_ID.into()),
    );
    assert!(
        !state
            .extension_ui
            .installed(nyawit_extensions::THEME_FOREST_ID)
            .expect("forest theme record")
            .enabled,
        "switch reverted when the payload cannot load"
    );
    assert!(state.sidebar.extension_notice.is_some());
    assert_eq!(crate::ui::theme::Palette::extension_theme_id(), None);
}
#[test]
fn a_busy_extension_refuses_a_second_mutating_action() {
    let (mut state, _dir, _theme_guard) = app();
    install_fixture(
        &mut state,
        IMPORTER,
        nyawit_extensions::Version::new(1, 4, 0),
    );
    // A manual archive for the importer is downloading.
    state
        .extension_ui
        .downloads_in_flight
        .insert(IMPORTER.to_owned());
    for msg in [
        SidebarMsg::ExtensionUpdateAsked(IMPORTER.into()),
        SidebarMsg::ExtensionRollback(IMPORTER.into()),
        SidebarMsg::ExtensionRepairAsked(IMPORTER.into()),
        SidebarMsg::ExtensionUninstallAsked(IMPORTER.into()),
    ] {
        let _ = handle(&mut state, msg);
        assert!(
            state.sidebar.extension_confirm.is_none(),
            "no second approval opens while busy"
        );
        assert!(
            state
                .sidebar
                .extension_notice
                .as_deref()
                .is_some_and(|notice| notice.contains("being downloaded")),
            "{:?}",
            state.sidebar.extension_notice
        );
    }
    assert!(state.extension_ui.installed(IMPORTER).is_some());
    assert!(state.extension_ui.maintenance_plans.is_empty());

    // Once the download lands, actions open again.
    download_ready(&mut state, Ok((IMPORTER.to_owned(), "Importer".to_owned())));
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionUninstallAsked(IMPORTER.into()),
    );
    assert!(matches!(
        state.sidebar.extension_confirm,
        Some(ExtConfirm::Uninstall { .. })
    ));
}

#[test]
fn a_pending_repair_never_starts_under_an_open_confirmation() {
    let (mut state, _dir, _theme_guard) = app();
    install_fixture(
        &mut state,
        IMPORTER,
        nyawit_extensions::Version::new(1, 4, 0),
    );
    // Repair was clicked before the catalog loaded; then a
    // confirmation for something else opened.
    state.extension_ui.pending_repair = Some(IMPORTER.to_owned());
    let _ = handle(&mut state, SidebarMsg::ExtensionInstallAsked(JWT.into()));
    let pending = state.sidebar.extension_confirm.clone();
    assert!(pending.is_some());
    let _ = store_catalogs_ready(&mut state, Vec::new());
    assert_eq!(
        state.sidebar.extension_confirm, pending,
        "the open confirmation was not replaced by the repair"
    );
    assert!(state.extension_ui.maintenance_plans.is_empty());
    assert!(state.extension_ui.pending_repair.is_none());
    assert!(
        state
            .sidebar
            .extension_notice
            .as_deref()
            .is_some_and(|notice| notice.contains("confirmation is open")),
        "{:?}",
        state.sidebar.extension_notice
    );
}

#[test]
fn a_catalog_fetched_for_a_removed_store_is_not_cached() {
    let (mut state, _dir, _theme_guard) = app();
    // The store was removed while its catalog fetched; the
    // late result must not resurrect its catalog in the
    // cache (a store re-added under the same id would be
    // offered the old store's listings as its own).
    let mut catalog = ext_ui::fixture_catalog();
    catalog.store_id = "missing-store".to_owned();
    let _ = store_catalogs_ready(
        &mut state,
        vec![("missing-store".to_owned(), Ok(Box::new(catalog)))],
    );
    assert!(
        state.extension_ui.catalogs.get("missing-store").is_none(),
        "removed store's catalog is not cached"
    );
}

#[test]
fn a_corrupt_theme_stays_off_its_surface_until_repaired() {
    let (mut state, _dir, _theme_guard) = app();
    install_data_pack(
        &mut state,
        nyawit_extensions::THEME_FOREST_ID,
        "Forest",
        "theme",
        "theme.json",
        r##"{"dark":true,"colors":{"background":"#101a12","surface":"#18241a","primary":"#7fb069","text":"#e6f0e4"}}"##,
    );
    // The payload still parses, but its manifest is another
    // version than the record: corrupt, so it must not
    // paint even though load_theme alone would succeed.
    let manifest_path = state
        .data_dir
        .join("extensions")
        .join(nyawit_extensions::THEME_FOREST_ID)
        .join("extension.toml");
    let manifest = std::fs::read_to_string(&manifest_path).expect("manifest");
    std::fs::write(
        &manifest_path,
        manifest.replace("version = \"0.1.0\"", "version = \"0.2.0\""),
    )
    .expect("swap manifest version");
    let problem = apply_data_extensions(&mut state, Some(nyawit_extensions::THEME_FOREST_ID));
    assert!(
        problem
            .as_deref()
            .is_some_and(|problem| problem.contains("corrupt")),
        "{problem:?}"
    );
    assert_eq!(
        crate::ui::theme::Palette::extension_theme_id(),
        None,
        "a corrupt theme never paints"
    );
}

fn install_fixture(state: &mut AppState, id: &str, version: nyawit_extensions::Version) {
    let plan = state
        .extension_ui
        .prepare_install(id, Some(version))
        .expect("prepare fixture install");
    let shown = state.extension_ui.installed(id).cloned();
    state
        .extension_ui
        .apply_confirmed(&plan, false, shown.as_ref())
        .expect("apply fixture install");
}

#[test]
fn repair_is_one_click_and_keeps_version_pin_and_switch() {
    let (mut state, _dir, _theme_guard) = app();
    install_fixture(
        &mut state,
        IMPORTER,
        nyawit_extensions::Version::new(1, 4, 0),
    );
    let _ = handle(&mut state, SidebarMsg::ExtensionPinToggled(IMPORTER.into()));
    // No payload on disk: health names it corrupt.
    let newly = refresh_health(&mut state);
    assert!(newly.iter().any(|(id, _, _)| id == IMPORTER));
    assert!(state.extension_ui.corrupt_reason(IMPORTER).is_some());

    // One click, no confirmation: exactly v1.4.0 re-downloads
    // even though v2.1.0 exists and the copy is pinned.
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionRepairAsked(IMPORTER.into()),
    );
    assert!(state.sidebar.extension_confirm.is_none());
    assert!(state.extension_ui.maintenance_in_flight.contains(IMPORTER));
    let plan = state
        .extension_ui
        .maintenance_plans
        .get(IMPORTER)
        .expect("repair plan in flight");
    assert_eq!(plan.action, nyawit_extensions::InstallAction::Repair);
    assert_eq!(plan.version, nyawit_extensions::Version::new(1, 4, 0));

    // A second click while downloading is refused, not queued.
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionRepairAsked(IMPORTER.into()),
    );
    assert!(state.sidebar.extension_notice.is_some());

    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionMaintenanceReady(Ok((
            IMPORTER.into(),
            "Postman Importer Plus".into(),
            "repaired (v1.4.0)".into(),
        ))),
    );
    let record = state.extension_ui.installed(IMPORTER).expect("record");
    assert_eq!(record.version, nyawit_extensions::Version::new(1, 4, 0));
    assert_eq!(
        record.pinned_version,
        Some(nyawit_extensions::Version::new(1, 4, 0)),
        "repair does not move the pin"
    );
    assert!(!state.extension_ui.maintenance_in_flight.contains(IMPORTER));
    assert!(
        state
            .status_message
            .as_deref()
            .is_some_and(|m| m.contains("repaired")),
        "repair is notified via status toast"
    );
    assert!(
        state.notifications.is_empty(),
        "local extension toasts do not pollute the GitHub notifications bell"
    );
}

#[test]
fn repair_with_new_permissions_asks_before_granting() {
    let (mut state, _dir, _theme_guard) = app();
    install_fixture(
        &mut state,
        IMPORTER,
        nyawit_extensions::Version::new(1, 4, 0),
    );
    // The catalog's v1.4.0 now also declares variables.read.
    let mut catalog = ext_ui::fixture_catalog();
    for extension in &mut catalog.extensions {
        if extension.id == IMPORTER {
            for release in &mut extension.versions {
                if release.version == nyawit_extensions::Version::new(1, 4, 0) {
                    release.permissions = vec![
                        nyawit_extensions::Permission::CollectionsWrite,
                        nyawit_extensions::Permission::VariablesRead,
                    ];
                }
            }
        }
    }
    state.extension_ui.catalogs.put(catalog);

    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionRepairAsked(IMPORTER.into()),
    );
    assert!(
        matches!(
            state.sidebar.extension_confirm,
            Some(ExtConfirm::Plan { ref plan, .. })
                if plan.action == nyawit_extensions::InstallAction::Repair
                    && plan.added_permissions
                        == [nyawit_extensions::Permission::VariablesRead]
        ),
        "the click opened the approval instead of granting"
    );
    assert!(state.extension_ui.maintenance_in_flight.is_empty());
    assert_eq!(
        state
            .extension_ui
            .installed(IMPORTER)
            .expect("record")
            .granted_permissions,
        [nyawit_extensions::Permission::CollectionsWrite],
        "nothing granted before approval"
    );

    // Confirming downloads first; the grant lands with the
    // verified payload, not before it.
    let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
    assert!(state.extension_ui.maintenance_in_flight.contains(IMPORTER));
    assert_eq!(
        state
            .extension_ui
            .installed(IMPORTER)
            .expect("record")
            .granted_permissions,
        [nyawit_extensions::Permission::CollectionsWrite]
    );
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionMaintenanceReady(Ok((
            IMPORTER.into(),
            "Postman Importer Plus".into(),
            "repaired (v1.4.0)".into(),
        ))),
    );
    assert_eq!(
        state
            .extension_ui
            .installed(IMPORTER)
            .expect("record")
            .granted_permissions,
        [
            nyawit_extensions::Permission::CollectionsWrite,
            nyawit_extensions::Permission::VariablesRead
        ]
    );
}

#[test]
fn auto_update_applies_unpinned_and_notifies_pinned_once() {
    let (mut state, _dir, _theme_guard) = app();
    let theme = "dev.nyawit.theme-palm-dusk";
    install_fixture(&mut state, theme, nyawit_extensions::Version::new(1, 0, 0));
    install_fixture(
        &mut state,
        IMPORTER,
        nyawit_extensions::Version::new(1, 4, 0),
    );
    let _ = handle(&mut state, SidebarMsg::ExtensionPinToggled(IMPORTER.into()));

    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionAutoUpdateCatalogReady(Ok(Box::new(ext_ui::fixture_catalog()))),
    );
    // Signed, permission-neutral, unpinned theme: downloading.
    assert!(state.extension_ui.maintenance_in_flight.contains(theme));
    assert!(!state.extension_ui.maintenance_in_flight.contains(IMPORTER));
    assert!(state.extension_ui.auto_update_last_check_unix.is_some());
    assert!(
        state
            .status_message
            .as_deref()
            .is_some_and(|m| m.contains("pinned")),
        "pinned update notified via status toast"
    );
    assert!(state.notifications.is_empty());

    // The next check does not announce the same version again.
    state.status_message = None;
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionAutoUpdateCatalogReady(Ok(Box::new(ext_ui::fixture_catalog()))),
    );
    assert!(state.status_message.is_none());

    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionMaintenanceReady(Ok((
            theme.into(),
            "Palm Dusk Theme".into(),
            "updated automatically to v2.0.0".into(),
        ))),
    );
    assert_eq!(
        state.extension_ui.installed(theme).expect("theme").version,
        nyawit_extensions::Version::new(2, 0, 0)
    );
    assert!(
        state
            .status_message
            .as_deref()
            .is_some_and(|m| m.contains("updated automatically"))
    );
    // The pinned copy never moved.
    assert_eq!(
        state
            .extension_ui
            .installed(IMPORTER)
            .expect("importer")
            .version,
        nyawit_extensions::Version::new(1, 4, 0)
    );
}

#[test]
fn auto_update_in_safe_mode_notifies_and_applies_nothing() {
    let (mut state, _dir, _theme_guard) = app();
    let theme = "dev.nyawit.theme-palm-dusk";
    install_fixture(&mut state, theme, nyawit_extensions::Version::new(1, 0, 0));
    state.extension_ui.installed.enter_safe_mode();
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionAutoUpdateCatalogReady(Ok(Box::new(ext_ui::fixture_catalog()))),
    );
    assert!(state.extension_ui.maintenance_in_flight.is_empty());
    assert!(
        state
            .status_message
            .as_deref()
            .is_some_and(|m| m.contains("safe mode is on")),
        "the held-back update is announced via status toast"
    );
    assert!(state.notifications.is_empty());
    assert_eq!(
        state.extension_ui.installed(theme).expect("theme").version,
        nyawit_extensions::Version::new(1, 0, 0)
    );
}

#[test]
fn auto_update_tick_respects_the_interval() {
    let (mut state, _dir, _theme_guard) = app();
    state.extension_ui.auto_update_last_check_unix = Some(now_unix());
    let _ = handle(&mut state, SidebarMsg::ExtensionAutoUpdateTick);
    assert!(
        !state.extension_ui.auto_check_in_flight,
        "a fresh check is not repeated"
    );
    state.extension_ui.auto_update_last_check_unix = None;
    let _ = handle(&mut state, SidebarMsg::ExtensionAutoUpdateTick);
    assert!(
        state.extension_ui.auto_check_in_flight,
        "never checked: due"
    );
    // Offline failure is silent and does not consume the
    // interval, so the next tick retries.
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionAutoUpdateCatalogReady(Err("offline".into())),
    );
    assert!(!state.extension_ui.auto_check_in_flight);
    assert!(state.extension_ui.auto_update_last_check_unix.is_none());
    assert!(state.notifications.is_empty());
}

#[test]
fn local_folder_install_asks_first_then_overrides_same_id() {
    let (mut state, dir, _theme_guard) = app();
    // A store copy of the importer is installed first.
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionInstallAsked(IMPORTER.into()),
    );
    let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
    assert_eq!(
        state
            .extension_ui
            .installed(IMPORTER)
            .expect("store copy")
            .source
            .store_id(),
        Some(nyawit_extensions::OFFICIAL_STORE_ID)
    );
    // The store archive lands first: while it downloads, a
    // local override of the same id is refused.
    download_ready(&mut state, Ok((IMPORTER.to_owned(), "Importer".to_owned())));

    // A dev folder with the same id: asking copies nothing
    // and records nothing; the approval shows the override.
    let source = dir.path().join("dev-importer");
    std::fs::create_dir_all(&source).expect("dev folder");
    std::fs::write(
        source.join("extension.toml"),
        format!(
            "id = \"{IMPORTER}\"\nname = \"Importer Dev\"\nversion = \"2.1.0\"\napi-version = \"0.4.0\"\nkind = \"importer\"\ndescription = \"Dev.\"\nauthor = \"Developer\"\nlicense = \"MIT\"\npermissions = [\"collections.write\"]\nentry = \"importer.wasm\"\n"
        ),
    )
    .expect("manifest");
    std::fs::write(source.join("importer.wasm"), b"\0asm").expect("entry");
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionLocalFolderPicked(Some(source.clone())),
    );
    assert!(matches!(
        state.sidebar.extension_confirm,
        Some(ExtConfirm::Local { ref plan, .. })
            if plan.manifest.id == IMPORTER
                && plan.current_source.as_ref().and_then(|s| s.store_id())
                    == Some(nyawit_extensions::OFFICIAL_STORE_ID)
    ));
    assert_eq!(
        state
            .extension_ui
            .installed(IMPORTER)
            .expect("still store copy")
            .source
            .store_id(),
        Some(nyawit_extensions::OFFICIAL_STORE_ID),
        "asking alone does not override"
    );

    // Cancelling changes nothing; asking again and
    // confirming copies the folder and labels it Local.
    let _ = handle(&mut state, SidebarMsg::ExtensionConfirmCancelled);
    let _ = handle(&mut state, SidebarMsg::ExtensionLocalInstallAsked);
    let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
    let record = state.extension_ui.installed(IMPORTER).expect("local copy");
    assert_eq!(record.source, nyawit_extensions::InstallSource::Local);
    assert_eq!(record.name, "Importer Dev");
    assert!(
        state
            .data_dir
            .join("extensions")
            .join(IMPORTER)
            .join("importer.wasm")
            .is_file(),
        "payload copied into the extensions directory"
    );
    assert!(source.join("importer.wasm").is_file(), "source untouched");
    assert!(
        state
            .sidebar
            .extension_notice
            .as_deref()
            .is_some_and(|notice| notice.contains("overriding")),
        "{:?}",
        state.sidebar.extension_notice
    );
    // No store update is offered for the local copy.
    assert!(state.extension_ui.update_available(IMPORTER).is_none());
    assert!(state.extension_ui.prepare_install(IMPORTER, None).is_err());

    // A folder without a manifest is refused with a notice
    // and no confirmation.
    let empty = dir.path().join("empty");
    std::fs::create_dir_all(&empty).expect("empty folder");
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionLocalFolderPicked(Some(empty)),
    );
    assert!(state.sidebar.extension_confirm.is_none());
    assert!(state.sidebar.extension_notice.is_some());
}

#[test]
fn failed_store_fetch_keeps_the_cached_catalog_offline() {
    let (mut state, _dir, _theme_guard) = app();
    assert!(state.extension_ui.market_entry(IMPORTER).is_some());
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionStoreCatalogsReady(vec![(
            nyawit_extensions::OFFICIAL_STORE_ID.to_owned(),
            Err("offline".into()),
        )]),
    );
    assert!(
        state.extension_ui.market_entry(IMPORTER).is_some(),
        "the cached catalog stays offered offline"
    );
    assert!(
        state
            .sidebar
            .extension_notice
            .as_deref()
            .is_some_and(|notice| notice.contains("last catalog fetched")),
        "{:?}",
        state.sidebar.extension_notice
    );

    // A later successful fetch replaces the cache and
    // clears the failure state.
    let mut catalog = ext_ui::fixture_catalog();
    catalog.fetched_at_unix = Some(now_unix());
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionStoreCatalogsReady(vec![(
            nyawit_extensions::OFFICIAL_STORE_ID.to_owned(),
            Ok(Box::new(catalog)),
        )]),
    );
    assert_eq!(
        state.extension_ui.catalog_status,
        ext_ui::CatalogStatus::Loaded
    );
}

#[test]
fn workspace_ui_view_opens_renders_and_closes() {
    let (mut state, _dir, _theme_guard) = app();
    state.sidebar.extension_selected = Some("dev.nyawit.ui-dashboard".into());
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionWorkspaceViewOpen {
            extension_id: "dev.nyawit.ui-dashboard".into(),
            view_id: "dashboard".into(),
            title: "API Health Dashboard".into(),
        },
    );
    assert!(state.sidebar.extension_selected.is_none());
    let active = state
        .sidebar
        .active_extension_workspace_tab()
        .expect("active tab");
    assert_eq!(active.extension_id, "dev.nyawit.ui-dashboard");
    assert_eq!(active.view_id, "dashboard");
    assert_eq!(active.title, "API Health Dashboard");

    // Opening a second view opens a second tab; reopening the first focuses it.
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionWorkspaceViewOpen {
            extension_id: "dev.nyawit.ui-metrics".into(),
            view_id: "metrics".into(),
            title: "Metrics".into(),
        },
    );
    assert_eq!(state.sidebar.extension_workspace_tabs.len(), 2);
    assert_eq!(state.sidebar.active_extension_tab, Some(1));
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionWorkspaceTabSelected {
            extension_id: "dev.nyawit.ui-dashboard".into(),
            view_id: "dashboard".into(),
        },
    );
    assert_eq!(state.sidebar.active_extension_tab, Some(0));

    state.sidebar.extension_workspace_tabs[0].tree = Some(nyawit_extensions::UiTree {
        root: 0,
        nodes: vec![nyawit_extensions::UiNode {
            kind: "heading".into(),
            text: Some("Dashboard".into()),
            action_id: None,
            direction: nyawit_extensions::UiDirection::Row,
            children: vec![],
        }],
    });
    let t = crate::ui::theme::Tokens::for_theme(0);
    {
        let _view = crate::ui::sidebar::extensions::workspace_ui_view(&state, t);
    }

    // Closing the active tab falls back to the remaining tab; closing that empties the list.
    let _ = handle(&mut state, SidebarMsg::ExtensionWorkspaceViewClosed);
    assert_eq!(state.sidebar.extension_workspace_tabs.len(), 1);
    assert_eq!(
        state
            .sidebar
            .active_extension_workspace_tab()
            .map(|t| t.view_id.as_str()),
        Some("metrics")
    );
    let _ = handle(&mut state, SidebarMsg::ExtensionWorkspaceViewClosed);
    assert!(state.sidebar.active_extension_workspace_tab().is_none());
    assert!(state.sidebar.extension_ui_panel.is_none());
}

#[test]
fn contributed_views_dock_by_location_without_duplicates() {
    let (mut state, _dir, _theme_guard) = app();
    state.sidebar.extension_views_schema.insert(
        "dev.nyawit.panel-demo".into(),
        vec![
            nyawit_extensions::ContributedView {
                id: "demo.sidebar".into(),
                title: "Demo Sidebar".into(),
                location: "sidebar".into(),
                command: None,
                icon: None,
                singleton: true,
                closable: true,
            },
            nyawit_extensions::ContributedView {
                id: "demo.bottom".into(),
                title: "Demo Bottom".into(),
                location: "panel".into(),
                command: None,
                icon: None,
                singleton: true,
                closable: true,
            },
        ],
    );
    for (view_id, title) in [
        ("demo.sidebar", "Demo Sidebar"),
        ("demo.bottom", "Demo Bottom"),
        ("demo.sidebar", "Demo Sidebar"),
    ] {
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionWorkspaceViewOpen {
                extension_id: "dev.nyawit.panel-demo".into(),
                view_id: view_id.into(),
                title: title.into(),
            },
        );
    }
    assert!(state.sidebar.active_extension_workspace_tab().is_none());
    assert_eq!(state.sidebar.extension_panels.len(), 2);
    assert_eq!(
        state.sidebar.extension_panels[0].placement,
        nyawit_extensions::ViewPlacement::Sidebar
    );
    assert_eq!(
        state.sidebar.extension_panels[1].placement,
        nyawit_extensions::ViewPlacement::Panel
    );
    let op = state
        .sidebar
        .extension_ops
        .begin(("dev.nyawit.panel-demo".into(), "demo.sidebar".into()));
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionUiResult {
            op,
            extension_id: "dev.nyawit.panel-demo".into(),
            view_id: "demo.sidebar".into(),
            tree: Ok(Some(nyawit_extensions::UiTree {
                root: 0,
                nodes: vec![nyawit_extensions::UiNode {
                    kind: "heading".into(),
                    text: Some("Hello panel".into()),
                    action_id: None,
                    direction: nyawit_extensions::UiDirection::Row,
                    children: vec![],
                }],
            })),
            actions: Vec::new(),
        },
    );
    assert!(state.sidebar.extension_panels[0].tree.is_some());
    assert!(state.sidebar.extension_panels[1].tree.is_none());
    let t = crate::ui::theme::Tokens::for_theme(0);
    assert!(
        crate::ui::sidebar::extensions::docked_panels(
            &state,
            t,
            nyawit_extensions::ViewPlacement::Sidebar
        )
        .is_some()
    );
    assert!(
        crate::ui::sidebar::extensions::docked_panels(
            &state,
            t,
            nyawit_extensions::ViewPlacement::Dialog
        )
        .is_none()
    );
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionPanelClosed {
            extension_id: "dev.nyawit.panel-demo".into(),
            view_id: "demo.sidebar".into(),
        },
    );
    assert_eq!(state.sidebar.extension_panels.len(), 1);
    assert_eq!(state.sidebar.extension_panels[0].view_id, "demo.bottom");
}

#[test]
fn opening_marketplace_tab_refreshes_cached_catalog() {
    let (mut state, _dir, _theme_guard) = app();
    state.extension_ui.catalog_status = ext_ui::CatalogStatus::Cached;
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionTabChanged(ExtTab::Marketplace),
    );
    assert_eq!(
        state.extension_ui.catalog_status,
        ext_ui::CatalogStatus::Loading
    );
}

#[test]
fn opening_the_extensions_panel_refreshes_the_catalog_on_any_tab() {
    let (mut state, _dir, _theme_guard) = app();
    state.sidebar.extension_tab = ExtTab::Installed;
    state.extension_ui.catalog_status = ext_ui::CatalogStatus::Cached;
    let _ = crate::app::update::update(
        &mut state,
        Message::Sidebar(SidebarMsg::PanelSelected(
            crate::message::SidebarPanel::Extensions,
        )),
    );
    assert_eq!(
        state.extension_ui.catalog_status,
        ext_ui::CatalogStatus::Loading,
        "opening the panel refreshes instead of showing the cache as current"
    );
}

#[test]
fn v04_ui_actions_and_input_drafts_dispatch_end_to_end() {
    let (mut state, _dir, _theme_guard) = app();
    let ext_id = "dev.test.v04";
    let ext_dir = state.data_dir.join("extensions").join(ext_id);
    std::fs::create_dir_all(&ext_dir).expect("ext dir");
    std::fs::write(
        ext_dir.join("extension.toml"),
        r#"
id = "dev.test.v04"
name = "V04 Demo"
version = "1.0.0"
api-version = "0.4.0"
kind = "ui"
description = "V04 action dispatch test"
author = "Test"
license = "MIT"
permissions = ["ui.panel"]
entry = "ui.wasm"

[[settings]]
key = "density"
title = "Density"
type = "string"
default = "normal"

[[views]]
id = "main"
title = "Main View"
location = "tab"
"#,
    )
    .expect("manifest");
    state
        .extension_ui
        .installed
        .register(nyawit_extensions::InstalledExtension {
            id: ext_id.to_owned(),
            name: "V04 Demo".to_owned(),
            kind: nyawit_extensions::ExtensionKind::Ui,
            version: nyawit_extensions::Version::new(1, 0, 0),
            source: nyawit_extensions::InstallSource::Local,
            enabled: true,
            granted_permissions: vec![nyawit_extensions::Permission::UiPanel],
            granted_capabilities: Vec::new(),
            pinned_version: None,
            previous_version: None,
            checksum_sha256: None,
            installed_at_unix: None,
        })
        .expect("register");

    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionUiActionsReady {
            extension_id: ext_id.to_owned(),
            title: "Run".to_owned(),
            actions: vec![
                nyawit_extensions::UiAction::Notify("saved".to_owned()),
                nyawit_extensions::UiAction::SetSetting {
                    key: "density".to_owned(),
                    value: "compact".to_owned(),
                },
                nyawit_extensions::UiAction::SetSetting {
                    key: "undeclared".to_owned(),
                    value: "evil".to_owned(),
                },
                nyawit_extensions::UiAction::OpenView {
                    view_id: "main".to_owned(),
                    location: "tab".to_owned(),
                },
            ],
        },
    );
    assert_eq!(
        state
            .extension_ui
            .settings_values
            .get(ext_id)
            .and_then(|m| m.get("density"))
            .map(String::as_str),
        Some("compact")
    );
    assert!(
        state
            .extension_ui
            .settings_values
            .get(ext_id)
            .and_then(|m| m.get("undeclared"))
            .is_none(),
        "undeclared settings must be ignored"
    );
    let active = state
        .sidebar
        .active_extension_workspace_tab()
        .expect("main tab open");
    assert_eq!(active.extension_id, ext_id);
    assert_eq!(active.view_id, "main");
    assert_eq!(active.title, "Main View");
    assert!(
        state
            .sidebar
            .extension_notice
            .as_deref()
            .is_some_and(|n| n.contains("saved") && n.contains("updated setting density"))
    );

    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionUiActionsReady {
            extension_id: ext_id.to_owned(),
            title: "Close".to_owned(),
            actions: vec![nyawit_extensions::UiAction::CloseView("main".to_owned())],
        },
    );
    assert!(state.sidebar.active_extension_workspace_tab().is_none());

    // Invalid javascript: URL must reject the whole batch cleanly.
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionUiActionsReady {
            extension_id: ext_id.to_owned(),
            title: "Bad".to_owned(),
            actions: vec![nyawit_extensions::UiAction::OpenUrl(
                "javascript:alert(1)".to_owned(),
            )],
        },
    );
    assert!(
        state
            .sidebar
            .extension_notice
            .as_deref()
            .is_some_and(|n| n.contains("rejected invalid UI actions"))
    );

    // Interactive input draft updates cleanly.
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionUiInputChanged {
            extension_id: ext_id.to_owned(),
            view_id: "main".to_owned(),
            action_id: "filter".to_owned(),
            value: "hello".to_owned(),
        },
    );
    assert_eq!(
        state
            .sidebar
            .extension_ui_inputs
            .get(&(ext_id.to_owned(), "main".to_owned(), "filter".to_owned()))
            .map(String::as_str),
        Some("hello")
    );
}

#[test]
fn settings_permission_gate_command_resolution_and_stale_op_guard() {
    let (mut state, _dir, _theme_guard) = app();
    let ext_id = "dev.test.screen";
    let ext_dir = state.data_dir.join("extensions").join(ext_id);
    std::fs::create_dir_all(&ext_dir).expect("ext dir");
    std::fs::write(
        ext_dir.join("extension.toml"),
        r#"
id = "dev.test.screen"
name = "Screen Demo"
version = "1.0.0"
api-version = "0.4.0"
kind = "ui"
description = "Screen gate test"
author = "Test"
license = "MIT"
permissions = ["ui.panel", "ui.settings"]
entry = "ui.wasm"

[[commands]]
id = "screen.open"
title = "Open Screen"

[[views]]
id = "main"
title = "Screen Main"
location = "main_tab"
command = "screen.open"

[[views]]
id = "prefs"
title = "Screen Prefs"
location = "settings"

[[settings_pages]]
id = "cfg"
title = "Screen Config"
view = "prefs"
"#,
    )
    .expect("manifest");
    state
        .extension_ui
        .installed
        .register(nyawit_extensions::InstalledExtension {
            id: ext_id.to_owned(),
            name: "Screen Demo".to_owned(),
            kind: nyawit_extensions::ExtensionKind::Ui,
            version: nyawit_extensions::Version::new(1, 0, 0),
            source: nyawit_extensions::InstallSource::Local,
            enabled: true,
            // Grant only ui.panel initially (no ui.settings).
            granted_permissions: vec![nyawit_extensions::Permission::UiPanel],
            granted_capabilities: Vec::new(),
            pinned_version: None,
            previous_version: None,
            checksum_sha256: None,
            installed_at_unix: None,
        })
        .expect("register");

    // Settings view denied without ui.settings permission.
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionWorkspaceViewOpen {
            extension_id: ext_id.to_owned(),
            view_id: "prefs".to_owned(),
            title: "Screen Prefs".to_owned(),
        },
    );
    assert!(state.sidebar.extension_settings_view.is_none());
    assert!(
        state
            .sidebar
            .extension_notice
            .as_deref()
            .is_some_and(|n| n.contains("ui.settings"))
    );

    // Command resolves to views.command = "screen.open" -> opens "main" tab.
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionCommandTriggered {
            extension_id: ext_id.to_owned(),
            command_id: "screen.open".to_owned(),
            title: "Open Screen".to_owned(),
        },
    );
    assert_eq!(
        state
            .sidebar
            .active_extension_workspace_tab()
            .map(|t| t.view_id.as_str()),
        Some("main")
    );

    // Stale ExtensionUiResult is ignored when a newer op started.
    let key = (ext_id.to_owned(), "main".to_owned());
    let op_old = state.sidebar.extension_ops.begin(key.clone());
    let op_new = state.sidebar.extension_ops.begin(key);
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionUiResult {
            op: op_old,
            extension_id: ext_id.to_owned(),
            view_id: "main".to_owned(),
            tree: Err("stale error".to_owned()),
            actions: Vec::new(),
        },
    );
    assert_eq!(state.sidebar.extension_ops.error(ext_id, "main"), None);
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionUiResult {
            op: op_new,
            extension_id: ext_id.to_owned(),
            view_id: "main".to_owned(),
            tree: Err("real error".to_owned()),
            actions: Vec::new(),
        },
    );
    assert_eq!(
        state.sidebar.extension_ops.error(ext_id, "main"),
        Some("real error")
    );
    // Grant ui.settings and open inline in Settings -> Extensions.
    let mut updated = state
        .extension_ui
        .installed(ext_id)
        .expect("record")
        .clone();
    updated
        .granted_permissions
        .push(nyawit_extensions::Permission::UiSettings);
    let _ = state.extension_ui.installed.uninstall(ext_id);
    state
        .extension_ui
        .installed
        .register(updated)
        .expect("re-register with ui.settings");
    let _ = handle(
        &mut state,
        SidebarMsg::ExtensionWorkspaceViewOpen {
            extension_id: ext_id.to_owned(),
            view_id: "prefs".to_owned(),
            title: "Screen Prefs".to_owned(),
        },
    );
    assert_eq!(
        state.settings_page,
        Some(crate::ui::settings::Page::Extensions)
    );
    assert_eq!(
        state
            .sidebar
            .extension_settings_view
            .as_ref()
            .map(|v| v.view_id.as_str()),
        Some("prefs")
    );
    let _ = handle(&mut state, SidebarMsg::ExtensionSettingsViewClosed);
    assert!(state.sidebar.extension_settings_view.is_none());
}
