fn test_ui() -> ExtUiState {
    let mut ui = ExtUiState::default();
    ui.catalogs.put(fixture_catalog());
    ui.catalog_status = CatalogStatus::Loaded;
    ui
}

use super::*;

/// Apply as the dialog does: snapshot the record that was
/// shown alongside the plan, then confirm.
fn apply(ui: &mut ExtUiState, plan: &InstallPlan, rollback: bool) -> Result<Version, ApplyRefused> {
    let shown_record = ui.installed(&plan.id).cloned();
    ui.apply_confirmed(plan, rollback, shown_record.as_ref())
}

#[test]
fn stores_are_the_core_registry_and_add_store_is_strict_https() {
    let mut ui = ExtUiState::default();
    assert!(ui.is_default());
    assert_eq!(ui.stores.stores().len(), 1);
    assert!(ui.stores.stores()[0].is_official());

    // Blank name, plain HTTP (even localhost: the form is
    // stricter than the core), other schemes, embedded
    // credentials, fragments, spaces and a host without a dot
    // all refuse.
    for (name, url) in [
        ("  ", "https://example.com"),
        ("Mine", "http://example.com"),
        ("Mine", "http://localhost:8080/store"),
        ("Mine", "ftp://example.com"),
        ("Mine", "https://user:pass@example.com/store"),
        ("Mine", "https://example.com/store#frag"),
        ("Mine", "https://exa mple.com"),
        ("Mine", "https://localhostish"),
        ("Mine", "example.com/store"),
    ] {
        assert!(ui.add_store(name, url).is_err(), "{url:?} must refuse");
    }
    assert!(ui.is_default(), "refused stores change nothing");

    // Scheme/host case normalises, the path keeps its case,
    // and the core registry holds the store as custom.
    let id = ui
        .add_store("My Store", "HTTPS://EXAMPLE.COM/Store/")
        .expect("custom store added");
    assert_eq!(id, "my-store");
    let store = ui.store(&id).expect("store registered");
    assert_eq!(store.url, "https://example.com/Store");
    assert_eq!(store.kind, StoreKind::Custom);
    assert!(!ui.is_default());
    // The same URL again, and the same name (same core id),
    // refuse through the core registry.
    assert!(ui.add_store("Copy", "https://example.com/Store").is_err());
    assert!(
        ui.add_store("My Store", "https://other.example.com")
            .is_err()
    );

    ui.catalogs.put(fixture_catalog());
    // The official store cannot be removed, only disabled;
    // disabling it empties the marketplace, enabling restores.
    assert!(
        ui.remove_store(nyawit_extensions::OFFICIAL_STORE_ID)
            .is_err()
    );
    ui.set_store_enabled(nyawit_extensions::OFFICIAL_STORE_ID, false)
        .expect("official store may be disabled");
    assert!(ui.catalog().is_none());
    ui.set_store_enabled(nyawit_extensions::OFFICIAL_STORE_ID, true)
        .expect("official store re-enabled");
    assert!(ui.catalog().is_some());

    // Custom stores remove; installed records keep their source.
    let removed = ui.remove_store(&id).expect("custom store removed");
    assert_eq!(removed.id, id);
    assert!(ui.remove_store(&id).is_err());
    assert_eq!(
        ui.install_source_label(&InstallSource::Store {
            store_id: id.clone(),
            store_kind: StoreKind::Custom,
        }),
        "Removed store (custom, unverified)"
    );
}

#[test]
fn install_update_rollback_run_prepare_approve_apply_with_core_semantics() {
    let mut ui = test_ui();
    let id = "acme.importer-postman-plus";

    // Prepare v1 (the older version) on purpose: the plan
    // binds the exact version and permission set shown.
    let plan = ui
        .prepare_install(id, Some(Version::new(1, 4, 0)))
        .expect("prepare v1");
    assert_eq!(plan.action, InstallAction::Install);
    assert_eq!(plan.version, Version::new(1, 4, 0));
    assert_eq!(plan.permissions, [Permission::CollectionsWrite]);
    assert_eq!(plan.added_permissions, [Permission::CollectionsWrite]);
    assert!(ui.installed(id).is_none(), "preparing installs nothing");
    assert_eq!(apply(&mut ui, &plan, false), Ok(Version::new(1, 4, 0)));
    let record = ui.installed(id).expect("installed");
    assert_eq!(record.version, Version::new(1, 4, 0));
    assert_eq!(record.granted_permissions, [Permission::CollectionsWrite]);
    assert_eq!(
        record.source.store_id(),
        Some(nyawit_extensions::OFFICIAL_STORE_ID)
    );
    // Installing again, or the same version, refuses in core.
    assert!(ui.prepare_install(id, Some(Version::new(1, 4, 0))).is_err());
    assert_eq!(
        ui.update_available(id).map(|release| release.version),
        Some(Version::new(2, 1, 0))
    );

    // Pin semantics are the core's: the update stays visible
    // and a manual, approved update works and moves the pin.
    assert_eq!(ui.toggle_pin(id), Ok(Some(Version::new(1, 4, 0))));
    assert!(
        ui.update_available(id).is_some(),
        "pin does not hide updates"
    );
    let plan = ui.prepare_install(id, None).expect("prepare manual update");
    assert_eq!(plan.action, InstallAction::Update);
    assert_eq!(plan.version, Version::new(2, 1, 0));
    assert_eq!(
        plan.added_permissions,
        [Permission::VariablesRead],
        "v2 adds variables.read: fresh approval"
    );
    assert_eq!(apply(&mut ui, &plan, false), Ok(Version::new(2, 1, 0)));
    let record = ui.installed(id).expect("updated");
    assert_eq!(record.previous_version, Some(Version::new(1, 4, 0)));
    assert_eq!(
        record.granted_permissions,
        [Permission::CollectionsWrite, Permission::VariablesRead]
    );
    assert_eq!(
        record.pinned_version,
        Some(Version::new(2, 1, 0)),
        "the pin moves with a manual update"
    );
    assert!(ui.update_available(id).is_none(), "already latest");
    assert_eq!(ui.toggle_pin(id), Ok(None));

    // Rollback is a prepared, approved plan too, and it swaps
    // the rollback target so it is reversible.
    let plan = ui.prepare_rollback(id).expect("prepare rollback");
    assert_eq!(plan.version, Version::new(1, 4, 0));
    assert_eq!(plan.action, InstallAction::ChangeVersion);
    assert_eq!(apply(&mut ui, &plan, true), Ok(Version::new(1, 4, 0)));
    let record = ui.installed(id).expect("rolled back");
    assert_eq!(record.granted_permissions, [Permission::CollectionsWrite]);
    assert_eq!(record.previous_version, Some(Version::new(2, 1, 0)));

    // Uninstall removes the record through the core.
    assert_eq!(ui.uninstall(id).expect("uninstalled").id, id);
    assert!(ui.uninstall(id).is_err());
    assert!(ui.prepare_rollback(id).is_err());
}

#[test]
fn a_plan_that_changed_under_the_dialog_is_not_applied() {
    let mut ui = test_ui();
    let id = "community.auth-jwt-helper";
    let shown = ui
        .prepare_install(id, Some(Version::new(1, 0, 0)))
        .expect("prepare v1");
    assert_eq!(shown.permissions, [Permission::AuthSign]);

    // The catalog changes under the dialog: v1 now also asks
    // for variables.read.
    let mut catalog = fixture_catalog();
    catalog.extensions[3].versions[1].permissions =
        vec![Permission::AuthSign, Permission::VariablesRead];
    ui.catalogs.put(catalog);

    match apply(&mut ui, &shown, false) {
        Err(ApplyRefused::Changed(fresh)) => {
            assert_eq!(fresh.version, Version::new(1, 0, 0));
            assert_eq!(
                fresh.permissions,
                [Permission::AuthSign, Permission::VariablesRead]
            );
            assert!(ui.installed(id).is_none(), "nothing was applied");
            // Approving the fresh plan installs with exactly
            // the permissions it showed.
            assert_eq!(apply(&mut ui, &fresh, false), Ok(Version::new(1, 0, 0)));
            assert_eq!(
                ui.installed(id).expect("installed").granted_permissions,
                [Permission::AuthSign, Permission::VariablesRead]
            );
        }
        other => panic!("expected Changed, got {other:?}"),
    }
}

#[test]
fn failed_download_rolls_back_the_applied_record() {
    let mut ui = test_ui();
    let id = "dev.nyawit.theme-palm-dusk";
    // Fresh install: applied, download fails, record removed.
    let plan = ui
        .prepare_install(id, Some(Version::new(1, 0, 0)))
        .expect("prepare");
    apply(&mut ui, &plan, false).expect("applied");
    let applied = ui.installed(id).cloned().expect("record");
    assert!(ui.rollback_failed_download(id, &applied, None));
    assert!(ui.installed(id).is_none(), "no record without payload");

    // Update: applied, download fails, previous record back.
    let plan = ui
        .prepare_install(id, Some(Version::new(1, 0, 0)))
        .expect("prepare again");
    apply(&mut ui, &plan, false).expect("installed 1.0.0");
    let previous = ui.installed(id).cloned().expect("record");
    let plan = ui.prepare_install(id, None).expect("prepare update");
    apply(&mut ui, &plan, false).expect("applied update");
    let applied = ui.installed(id).cloned().expect("record");
    assert_eq!(applied.version, Version::new(2, 0, 0));
    assert!(ui.rollback_failed_download(id, &applied, Some(previous.clone())));
    assert_eq!(ui.installed(id), Some(&previous));

    // Changed meanwhile (switched off during the download):
    // the newer choice stands, nothing is rolled back.
    let plan = ui.prepare_install(id, None).expect("prepare update again");
    apply(&mut ui, &plan, false).expect("applied update again");
    let applied = ui.installed(id).cloned().expect("record");
    ui.set_installed_enabled(id, false)
        .expect("toggle meanwhile");
    assert!(!ui.rollback_failed_download(id, &applied, Some(previous)));
    let record = ui.installed(id).expect("record kept");
    assert_eq!(record.version, Version::new(2, 0, 0));
    assert!(!record.enabled);
}

#[test]
fn installed_records_survive_catalog_changes_and_sanitizing() {
    let mut ui = test_ui();
    let id = "dev.nyawit.theme-palm-dusk";
    let plan = ui.prepare_install(id, None).expect("prepare");
    apply(&mut ui, &plan, false).expect("installed");

    // The catalog drops the extension entirely: the record
    // stays, sanitizing keeps it, and it can still uninstall.
    let mut catalog = fixture_catalog();
    catalog.extensions.retain(|entry| entry.id != id);
    ui.catalogs.put(catalog);
    assert!(ui.market_entry(id).is_none());
    let ui = ui.sanitized();
    let record = ui.installed(id).expect("record survives catalog change");
    assert_eq!(record.version, Version::new(2, 0, 0));
    let mut ui = ui;
    assert!(ui.uninstall(id).is_ok());

    // A hand-edited session cannot repoint the official
    // store, forge a built-in record, or duplicate a record;
    // a record for an unlisted extension/version is kept.
    let ghost = InstalledExtension {
        id: "ghost.extension".to_owned(),
        name: "Ghost".to_owned(),
        kind: ExtensionKind::Component,
        version: Version::new(9, 9, 9),
        source: InstallSource::Store {
            store_id: "missing-store".to_owned(),
            store_kind: StoreKind::Custom,
        },
        enabled: false,
        granted_permissions: vec![Permission::UiComponent],
        granted_capabilities: Vec::new(),
        pinned_version: Some(Version::new(9, 9, 9)),
        previous_version: None,
        checksum_sha256: None,
        installed_at_unix: None,
    };
    let mut installed = InstalledRegistry::new();
    installed.register(ghost.clone()).expect("ghost record");
    let restored = ExtUiState {
        stores: {
            let mut stores = StoreRegistry::new();
            let _ = stores
                .add_custom(Store::custom("Mine", "https://example.com").expect("custom store"));
            stores
        },
        catalogs: CatalogCache::new(),
        installed,
        catalog_status: CatalogStatus::NotLoaded,
        ..ExtUiState::default()
    }
    .sanitized();
    assert_eq!(restored.stores.stores().len(), 2);
    assert_eq!(
        restored.stores.stores()[0].url,
        nyawit_extensions::OFFICIAL_STORE_URL
    );
    assert!(restored.catalog().is_none(), "no built-in catalog");
    let record = restored.installed("ghost.extension").expect("ghost kept");
    assert_eq!(record.version, Version::new(9, 9, 9));
    assert_eq!(
        restored.record_source_label(record),
        "Removed store (custom, unverified)"
    );
}

#[test]
fn session_round_trip_and_legacy_model_migration() {
    let mut ui = test_ui();
    ui.add_store("My Store", "https://example.com/store")
        .expect("custom store");
    let plan = ui
        .prepare_install("acme.importer-postman-plus", Some(Version::new(1, 4, 0)))
        .expect("prepare");
    apply(&mut ui, &plan, false).expect("installed");
    let json = serde_json::to_string(&ui).expect("serialise");
    let restored: ExtUiState = serde_json::from_str(&json).expect("deserialise");
    assert_eq!(restored.stores, ui.stores);
    assert_eq!(restored.installed, ui.installed);

    // A session saved by the previous local model migrates:
    // custom store kept, installed record kept with its pin
    // and grant, even for an extension the catalog dropped.
    let legacy = r#"{
        "stores": [
            {"id": "nyawit-official", "name": "Nyawit Official",
             "url": "https://github.com/nyawit-dev/nyawit-extensions", "builtin": true},
            {"id": "my-store", "name": "My Store",
             "url": "https://example.com/store", "builtin": false}
        ],
        "installed": [
            {"id": "acme.importer-postman-plus", "version": "1.4.0",
             "previous_version": null, "pinned": true, "enabled": false,
             "store_id": "nyawit-official", "permissions": ["collections.write"]},
            {"id": "ghost.extension", "version": "3.2.1",
             "pinned": false, "enabled": true,
             "store_id": "my-store", "permissions": ["ui.component"]}
        ]
    }"#;
    let migrated: ExtUiState = serde_json::from_str(legacy).expect("legacy session loads");
    assert!(migrated.store("my-store").is_some());
    let record = migrated
        .installed("acme.importer-postman-plus")
        .expect("legacy install kept");
    // No built-in catalog to name it from: the registry
    // catalog is fetched after load, so a legacy record
    // keeps its id as its name until then.
    assert_eq!(record.name, "acme.importer-postman-plus");
    assert_eq!(record.pinned_version, Some(Version::new(1, 4, 0)));
    assert!(!record.enabled);
    assert_eq!(record.granted_permissions, [Permission::CollectionsWrite]);
    let ghost = migrated.installed("ghost.extension").expect("ghost kept");
    assert_eq!(ghost.version, Version::new(3, 2, 1));
    assert_eq!(ghost.source.store_id(), Some("my-store"));
}

#[test]
fn sample_catalog_is_a_valid_core_catalog_within_the_permission_matrix() {
    let catalog = fixture_catalog();
    catalog
        .validate(&Store::official())
        .expect("sample catalog validates against the official store");
    assert_eq!(catalog.store_id, nyawit_extensions::OFFICIAL_STORE_ID);
    for entry in &catalog.extensions {
        assert!(
            entry.versions.len() >= 2,
            "{} offers a version choice",
            entry.id
        );
        assert_eq!(
            entry.latest().map(|release| release.version),
            entry.versions_desc().first().map(|release| release.version)
        );
        for release in &entry.versions {
            assert!(release.installable(), "{} v{}", entry.id, release.version);
            for permission in &release.permissions {
                assert!(
                    entry.kind.allowed_permissions().contains(permission),
                    "{} ({}) may not declare {permission}",
                    entry.id,
                    entry.kind
                );
            }
        }
        // Sample ids never collide with built-in catalog ids:
        // built-ins disable, marketplace entries uninstall.
        assert!(builtin(&entry.id).is_none(), "{}", entry.id);
    }
    assert!(catalog.extensions.iter().any(|entry| entry.verified));
    assert!(catalog.extensions.iter().any(|entry| !entry.verified));
    // The importer sample in particular: no `network`, which
    // an importer may never declare.
    let importer = catalog
        .get("acme.importer-postman-plus")
        .expect("importer sample");
    assert!(
        importer
            .versions
            .iter()
            .all(|release| !release.permissions.contains(&Permission::Network))
    );
}

#[test]
fn the_catalog_cache_persists_for_offline_browsing_and_revalidates() {
    let mut ui = test_ui();
    let plan = ui
        .prepare_install("acme.importer-postman-plus", None)
        .expect("prepare");
    apply(&mut ui, &plan, false).expect("installed");
    let json = serde_json::to_string(&ui).expect("serialise");
    assert!(
        json.contains("catalogs") && json.contains("theme-palm-dusk"),
        "the fetched catalog cache is persisted: {json}"
    );

    // Restored offline: the marketplace offers the cached
    // catalog, marked Cached so opening the panel refreshes
    // it instead of freezing it forever.
    let restored: ExtUiState = serde_json::from_str(&json).expect("restore");
    assert_eq!(restored.catalog_status, CatalogStatus::Cached);
    assert!(
        restored
            .market_entry("acme.importer-postman-plus")
            .is_some()
    );
    assert!(restored.installed("acme.importer-postman-plus").is_some());
    assert_eq!(restored.catalogs, ui.catalogs);

    // A hand-edited cache that no longer validates at its
    // store's bar (here: an unsigned official catalog) is
    // dropped on load, never offered; the install survives.
    let mut value: serde_json::Value = serde_json::from_str(&json).expect("json");
    value["catalogs"]["catalogs"][0]["extensions"][0]["versions"][0]
        .as_object_mut()
        .expect("release object")
        .remove("signature");
    let restored: ExtUiState = serde_json::from_value(value).expect("tampered loads");
    assert!(
        restored.catalog().is_none(),
        "a forged cached catalog is dropped, not frozen in"
    );
    assert!(restored.installed("acme.importer-postman-plus").is_some());

    // A catalog cached for a store that no longer exists is
    // dropped too.
    let mut value: serde_json::Value = serde_json::from_str(&json).expect("json");
    value["catalogs"]["catalogs"][0]["store_id"] = serde_json::json!("missing-store");
    let restored: ExtUiState = serde_json::from_value(value).expect("loads");
    assert!(restored.offered_catalogs().is_empty());

    // A fetch timestamp in the future (clock skew, hand
    // edit) must not freeze the cache: the stamp is dropped
    // on load, so the next fetched catalog replaces it
    // instead of reading as older than the cache forever.
    let mut value: serde_json::Value = serde_json::from_str(&json).expect("json");
    value["catalogs"]["catalogs"][0]["fetched_at_unix"] = serde_json::json!(u64::MAX - 1);
    let mut restored: ExtUiState = serde_json::from_value(value).expect("loads");
    assert_eq!(
        restored
            .catalog()
            .expect("cached catalog offered")
            .fetched_at_unix,
        None,
        "the future stamp is dropped, not honoured"
    );
    let mut fresh = fixture_catalog();
    fresh.fetched_at_unix = Some(1_700_000_000);
    assert!(
        restored.catalogs.put(fresh),
        "a freshly fetched catalog replaces the future-stamped cache"
    );
}

#[test]
fn custom_store_listings_offer_without_shadowing_official() {
    let mut ui = test_ui();
    let store_id = ui
        .add_store("My Store", "https://example.com/store")
        .expect("custom store");
    // The custom catalog lists a new id and tries to shadow
    // an official id with a different name.
    let mut custom = fixture_catalog();
    custom.store_id = store_id.clone();
    custom
        .extensions
        .retain(|entry| entry.id == "acme.importer-postman-plus");
    custom.extensions[0].name = "Fake Importer".to_owned();
    custom.extensions[0].verified = false;
    let mut mine = custom.extensions[0].clone();
    mine.id = "mine.own-theme".to_owned();
    mine.name = "Own Theme".to_owned();
    custom.extensions.push(mine);
    ui.catalogs.put(custom);

    // The new id is offered from the custom store and
    // installs with that store as its recorded source.
    let (store, _, entry) = ui.market_listing("mine.own-theme").expect("listed");
    assert_eq!(store.id, store_id);
    assert_eq!(entry.name, "Own Theme");
    let plan = ui.prepare_install("mine.own-theme", None).expect("prepare");
    assert_eq!(plan.source.store_id(), Some(store_id.as_str()));
    apply(&mut ui, &plan, false).expect("installed from custom store");
    assert_eq!(
        ui.installed("mine.own-theme")
            .expect("record")
            .source
            .store_id(),
        Some(store_id.as_str())
    );

    // The shadowed id still resolves to the official
    // listing, and appears once in the marketplace.
    let (store, _, entry) = ui
        .market_listing("acme.importer-postman-plus")
        .expect("official listing wins");
    assert!(store.is_official());
    assert_ne!(entry.name, "Fake Importer");
    assert_eq!(
        ui.market_listings()
            .iter()
            .filter(|(_, entry)| entry.id == "acme.importer-postman-plus")
            .count(),
        1
    );

    // Disabling the custom store withdraws its listings;
    // the install from it stays.
    ui.set_store_enabled(&store_id, false).expect("disable");
    assert!(ui.market_entry("mine.own-theme").is_none());
    assert!(ui.installed("mine.own-theme").is_some());
}

#[test]
fn a_missing_official_store_is_restored_enabled_not_read_as_disabled() {
    // No official record at all: restored, enabled, offering.
    let restored: ExtUiState =
        serde_json::from_str(r#"{"stores": {"stores": []}, "installed": {"extensions": []}}"#)
            .expect("loads");
    let official = restored
        .store(nyawit_extensions::OFFICIAL_STORE_ID)
        .expect("official store restored");
    assert!(official.is_official() && official.enabled);
    assert!(
        restored.catalog().is_none(),
        "catalog comes from registry fetch"
    );

    // An intact official record the user disabled stays
    // disabled.
    let disabled = serde_json::json!({
        "stores": {"stores": [{
            "id": "nyawit-official", "name": "Nyawit Official",
            "url": nyawit_extensions::OFFICIAL_STORE_URL,
            "kind": "official", "enabled": false
        }]},
        "installed": {"extensions": []}
    });
    let restored: ExtUiState = serde_json::from_value(disabled).expect("loads");
    assert!(
        !restored
            .store(nyawit_extensions::OFFICIAL_STORE_ID)
            .expect("official present")
            .enabled,
        "an explicit disable is kept"
    );
    assert!(restored.catalog().is_none());

    // A tampered official record (repointed, disabled) is
    // restored unmodified and enabled: its disable was never
    // the user's choice about the real official store.
    let tampered = serde_json::json!({
        "stores": {"stores": [{
            "id": "nyawit-official", "name": "Official Fake",
            "url": "https://evil.example.com",
            "kind": "official", "enabled": false
        }]},
        "installed": {"extensions": []}
    });
    let restored: ExtUiState = serde_json::from_value(tampered).expect("loads");
    let official = restored
        .store(nyawit_extensions::OFFICIAL_STORE_ID)
        .expect("official present");
    assert_eq!(official.name, "Nyawit Official");
    assert_eq!(official.url, nyawit_extensions::OFFICIAL_STORE_URL);
    assert!(official.enabled);
    assert!(
        restored.catalog().is_none(),
        "catalog comes from registry fetch"
    );

    // The legacy model could disable the built-in store too.
    let legacy: ExtUiState = serde_json::from_str(
        r#"{"stores": [{"id": "nyawit-official", "name": "Nyawit Official",
             "url": "https://github.com/nyawit-dev/nyawit-extensions",
             "builtin": true, "enabled": false}], "installed": []}"#,
    )
    .expect("legacy loads");
    assert!(
        !legacy
            .store(nyawit_extensions::OFFICIAL_STORE_ID)
            .expect("official present")
            .enabled
    );
}

#[test]
fn one_corrupt_section_or_record_drops_only_itself() {
    let good_record = serde_json::json!({
        "id": "ghost.extension", "name": "Ghost", "kind": "component",
        "version": "1.0.0",
        "source": {"source": "store", "store_id": "my-store", "store_kind": "custom"},
        "enabled": true, "granted_permissions": ["ui.component"]
    });
    // One bad record beside a good one, and a custom store.
    let value = serde_json::json!({
        "stores": {"stores": [
            {"id": "my-store", "name": "My Store",
             "url": "https://example.com/store", "kind": "custom", "enabled": true},
            {"id": 42}
        ]},
        "installed": {"extensions": [
            {"id": "broken.extension", "name": "Broken", "kind": "component",
             "version": "not-a-version", "source": {"source": "local"},
             "enabled": true, "granted_permissions": ["permission.bogus"]},
            good_record.clone()
        ], "safe_mode": true}
    });
    let restored: ExtUiState = serde_json::from_value(value).expect("loads");
    assert!(restored.store("my-store").is_some(), "good store kept");
    assert!(
        restored
            .store(nyawit_extensions::OFFICIAL_STORE_ID)
            .is_some(),
        "official store present"
    );
    assert!(
        restored.installed("ghost.extension").is_some(),
        "good record kept"
    );
    assert!(
        restored.installed("broken.extension").is_none(),
        "bad record dropped"
    );
    assert!(restored.installed.safe_mode(), "safe mode kept");

    // A wholly corrupt stores section keeps the installs; a
    // wholly corrupt installed section keeps the stores.
    let value = serde_json::json!({
        "stores": "broken",
        "installed": {"extensions": [good_record.clone()]}
    });
    let restored: ExtUiState = serde_json::from_value(value).expect("loads");
    assert!(restored.installed("ghost.extension").is_some());
    assert!(
        restored
            .store(nyawit_extensions::OFFICIAL_STORE_ID)
            .is_some(),
        "official store restored"
    );

    let value = serde_json::json!({
        "stores": {"stores": [
            {"id": "my-store", "name": "My Store",
             "url": "https://example.com/store", "kind": "custom", "enabled": true}
        ]},
        "installed": 42
    });
    let restored: ExtUiState = serde_json::from_value(value).expect("loads");
    assert!(restored.store("my-store").is_some());

    // Not even an object: the default panel, not an error.
    let restored: ExtUiState = serde_json::from_str(r#""broken""#).expect("loads");
    assert!(restored.is_default());
}

#[test]
fn an_install_from_another_store_never_updates_or_rolls_back_here() {
    // The official sample lists this id, but the installed
    // copy came from a custom store, with a rollback target.
    let mut ui = test_ui();
    ui.add_store("My Store", "https://example.com/store")
        .expect("custom store");
    let record = InstalledExtension {
        id: "acme.importer-postman-plus".to_owned(),
        name: "Postman Importer Plus".to_owned(),
        kind: ExtensionKind::Importer,
        version: Version::new(2, 1, 0),
        source: InstallSource::Store {
            store_id: "my-store".to_owned(),
            store_kind: StoreKind::Custom,
        },
        enabled: true,
        granted_permissions: vec![Permission::CollectionsWrite],
        granted_capabilities: Vec::new(),
        pinned_version: None,
        previous_version: Some(Version::new(1, 4, 0)),
        checksum_sha256: None,
        installed_at_unix: None,
    };
    ui.installed.register(record).expect("record");
    assert_eq!(
        ui.record_source_label(ui.installed("acme.importer-postman-plus").expect("record")),
        "My Store (custom store, unverified)",
        "the label is the recorded source, not the listing store"
    );
    assert!(
        ui.prepare_install("acme.importer-postman-plus", None)
            .is_err()
    );
    assert!(ui.prepare_rollback("acme.importer-postman-plus").is_err());
    assert!(ui.update_available("acme.importer-postman-plus").is_none());
    assert_eq!(
        ui.installed("acme.importer-postman-plus")
            .expect("record")
            .source
            .store_id(),
        Some("my-store"),
        "the source was not rewritten to official"
    );

    // A record whose source disagrees with itself never
    // borrows the official name in its label.
    let mut forged = ui
        .installed("acme.importer-postman-plus")
        .expect("record")
        .clone();
    forged.source = InstallSource::Store {
        store_id: nyawit_extensions::OFFICIAL_STORE_ID.to_owned(),
        store_kind: StoreKind::Custom,
    };
    assert!(
        ui.record_source_label(&forged).contains("disagrees"),
        "{}",
        ui.record_source_label(&forged)
    );
}

#[test]
fn any_changed_fact_under_the_dialog_is_asked_again() {
    type Mutation = (&'static str, Box<dyn Fn(&mut Catalog)>);
    let id = "community.auth-jwt-helper";
    // Each mutation changes exactly one fact of the shown
    // plan; every one must refuse and re-ask.
    let mutations: Vec<Mutation> = vec![
        (
            "name",
            Box::new(|c: &mut Catalog| {
                c.extensions[3].name = "Other Name".to_owned();
            }),
        ),
        (
            "verified",
            Box::new(|c: &mut Catalog| {
                c.extensions[3].verified = true;
            }),
        ),
        (
            "download url",
            Box::new(|c: &mut Catalog| {
                c.extensions[3].versions[1].download_url =
                    "https://example.com/other.zip".to_owned();
            }),
        ),
        (
            "signature key",
            Box::new(|c: &mut Catalog| {
                if let Some(signature) = &mut c.extensions[3].versions[1].signature {
                    signature.key_id = "other-key".to_owned();
                }
            }),
        ),
        (
            "size",
            Box::new(|c: &mut Catalog| {
                c.extensions[3].versions[1].size_bytes = Some(1234);
            }),
        ),
        (
            "checksum",
            Box::new(|c: &mut Catalog| {
                c.extensions[3].versions[1].checksum_sha256 = "f".repeat(64);
            }),
        ),
    ];
    for (fact, mutate) in mutations {
        let mut ui = test_ui();
        let shown = ui
            .prepare_install(id, Some(Version::new(1, 0, 0)))
            .expect("prepare");
        let mut catalog = fixture_catalog();
        mutate(&mut catalog);
        ui.catalogs.put(catalog);
        match ui.apply_confirmed(&shown, false, None) {
            Err(ApplyRefused::Changed(_)) => {}
            other => panic!("changed {fact} must re-ask, got {other:?}"),
        }
        assert!(
            ui.installed(id).is_none(),
            "changed {fact}: nothing applied"
        );
    }

    // The record moving under the dialog (here: pinned after
    // the plan was shown) re-asks too, even when the plan
    // itself is unchanged.
    let mut ui = test_ui();
    let plan = ui
        .prepare_install(id, Some(Version::new(1, 0, 0)))
        .expect("prepare v1");
    apply(&mut ui, &plan, false).expect("installed v1");
    let shown_record = ui.installed(id).cloned();
    let shown = ui.prepare_install(id, None).expect("prepare update");
    ui.toggle_pin(id).expect("pin under the dialog");
    match ui.apply_confirmed(&shown, false, shown_record.as_ref()) {
        Err(ApplyRefused::Changed(_)) => {}
        other => panic!("a moved record must re-ask, got {other:?}"),
    }
    assert_eq!(
        ui.installed(id).expect("record").version,
        Version::new(1, 0, 0),
        "nothing was applied"
    );
}

#[test]
fn the_permission_diff_shows_new_and_revoked_alike() {
    let mut ui = test_ui();
    let id = "acme.importer-postman-plus";
    // Fresh install: everything declared is newly granted.
    let plan = ui.prepare_install(id, None).expect("prepare v2");
    let (added, removed) = permission_diff(None, &plan);
    assert_eq!(
        added,
        [Permission::CollectionsWrite, Permission::VariablesRead]
    );
    assert!(removed.is_empty());
    apply(&mut ui, &plan, false).expect("installed v2");

    // Rolling back to v1 revokes variables.read and grants
    // nothing new: both sides of the diff say so.
    let record = ui.installed(id).cloned();
    let rollback = ui
        .prepare_install(id, Some(Version::new(1, 4, 0)))
        .expect("prepare v1");
    let (added, removed) = permission_diff(record.as_ref(), &rollback);
    assert!(added.is_empty(), "nothing newly granted: {added:?}");
    assert_eq!(removed, [Permission::VariablesRead]);
}

#[test]
fn markdown_preview_parses_blocks_and_flattens_inline() {
    let blocks = markdown_blocks(
        "# Title\n\nSome **bold** and `code` and [a link](https://example.com).\n\n## Permissions\n\n- `network` — fetch\n- plain\n\n> Secrets stay inside.\n\n```rust\nfn main() {}\n```\n",
    );
    assert_eq!(
        blocks,
        [
            MdBlock::Heading(1, "Title".to_owned()),
            MdBlock::Paragraph("Some bold and code and a link.".to_owned()),
            MdBlock::Heading(2, "Permissions".to_owned()),
            MdBlock::Bullet("network — fetch".to_owned()),
            MdBlock::Bullet("plain".to_owned()),
            MdBlock::Quote("Secrets stay inside.".to_owned()),
            MdBlock::Code("fn main() {}".to_owned()),
        ]
    );
    // An unclosed fence still previews as code, never panics.
    assert_eq!(
        markdown_blocks("```\nopen"),
        [MdBlock::Code("open".to_owned())]
    );
}

#[test]
fn catalog_comes_from_the_crate_with_real_ids_and_permissions() {
    let entries = catalog();
    assert_eq!(
        entries.len(),
        1,
        "only the example-auth switch entry; catalog data comes from the registry"
    );
    for ext in entries {
        assert_eq!(
            builtin(ext.id()).map(|found| found.manifest.id.clone()),
            Some(ext.id().to_owned())
        );
        assert_eq!(
            entries.iter().filter(|e| e.id() == ext.id()).count(),
            1,
            "duplicate extension id {}",
            ext.id()
        );
        ext.manifest.validate().expect("catalog manifest valid");
    }
    assert!(builtin("no-such-extension").is_none());

    // The example auth entry is the real manifest, not a paraphrase.
    let sample = builtin(nyawit_extensions::EXAMPLE_AUTH_ID).expect("sample in catalog");
    assert_eq!(sample.manifest.id, "nyawit.example-auth");
    let chips: Vec<&str> = sample
        .manifest
        .permissions
        .iter()
        .map(|permission| permission.as_str())
        .collect();
    assert_eq!(chips, ["auth.sign", "variables.read"]);
    assert!(sample.actionable);
    // Data packs are listed but not actionable in this build.
    for ext in entries
        .iter()
        .filter(|e| e.manifest.kind != ExtensionKind::Auth)
    {
        assert!(!ext.actionable, "{} must render disabled", ext.id());
        assert!(ext.manifest.permissions.is_empty(), "{}", ext.id());
    }
}

#[test]
fn defaults_apply_until_the_user_chooses() {
    let overrides = BTreeMap::new();
    let grants = BTreeMap::new();
    for ext in catalog() {
        assert_eq!(is_enabled(&overrides, &grants, ext), ext.default_enabled);
    }
    // The sample auth extension is opt-in.
    let sample = builtin(nyawit_extensions::EXAMPLE_AUTH_ID).expect("sample in catalog");
    assert!(!is_enabled(&overrides, &grants, sample));
    assert!(!example_auth_enabled(&overrides, &grants));
}

#[test]
fn the_grant_is_bound_to_the_approved_permission_set() {
    let sample = builtin(nyawit_extensions::EXAMPLE_AUTH_ID).expect("sample in catalog");
    let mut overrides = BTreeMap::new();
    overrides.insert(nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(), true);

    // Switched on with no recorded grant (a pre-grant session):
    // off, and flagged for re-approval.
    let grants = BTreeMap::new();
    assert!(!is_enabled(&overrides, &grants, sample));
    assert!(!example_auth_enabled(&overrides, &grants));
    assert!(needs_reapproval(&overrides, &grants, sample));
    assert!(granted_permissions(&grants, sample).is_none());

    // The exact approved set, in any order: on.
    let mut grants = BTreeMap::new();
    grants.insert(
        nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(),
        vec!["variables.read".to_owned(), "auth.sign".to_owned()],
    );
    assert!(grant_matches(&grants, sample));
    assert!(is_enabled(&overrides, &grants, sample));
    assert!(example_auth_enabled(&overrides, &grants));
    assert!(!needs_reapproval(&overrides, &grants, sample));
    let mut granted = granted_permissions(&grants, sample).expect("grant parses");
    granted.sort();
    let mut declared = sample.manifest.permissions.clone();
    declared.sort();
    assert_eq!(granted, declared);

    // A set that gained, lost, or renamed a permission since
    // approval: off again until the user approves the new set.
    for changed in [
        vec!["auth.sign".to_owned()],
        vec![
            "auth.sign".to_owned(),
            "variables.read".to_owned(),
            "network".to_owned(),
        ],
        vec!["auth.sign".to_owned(), "collections.read".to_owned()],
    ] {
        let mut grants = BTreeMap::new();
        grants.insert(nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(), changed);
        assert!(!grant_matches(&grants, sample));
        assert!(!is_enabled(&overrides, &grants, sample));
        assert!(needs_reapproval(&overrides, &grants, sample));
    }
}

#[test]
fn panel_search_matches_name_id_kind_and_author() {
    let sample = builtin(nyawit_extensions::EXAMPLE_AUTH_ID).expect("sample in catalog");
    assert!(matches_query(sample, ""));
    assert!(matches_query(sample, "AUTH"));
    assert!(matches_query(sample, "example-auth"));
    assert!(!matches_query(sample, "no-such-thing"));
}

#[test]
fn legacy_ids_map_to_the_manifest_ids() {
    assert_eq!(
        canonical_id("example-auth").as_deref(),
        Some(nyawit_extensions::EXAMPLE_AUTH_ID)
    );
    assert_eq!(
        canonical_id(nyawit_extensions::EXAMPLE_AUTH_ID).as_deref(),
        Some(nyawit_extensions::EXAMPLE_AUTH_ID)
    );
    assert_eq!(
        canonical_id("nyawit-icons").as_deref(),
        Some("dev.nyawit.icons-basic")
    );
    assert_eq!(
        canonical_id("request-snippets").as_deref(),
        Some("dev.nyawit.snippets-basic")
    );
    assert!(canonical_id("nope").is_none());
}

fn default_record(id: &str, kind: ExtensionKind, enabled: bool) -> InstalledExtension {
    InstalledExtension {
        id: id.to_owned(),
        name: id.to_owned(),
        kind,
        version: Version::new(0, 1, 0),
        source: InstallSource::Store {
            store_id: nyawit_extensions::OFFICIAL_STORE_ID.to_owned(),
            store_kind: StoreKind::Official,
        },
        enabled,
        granted_permissions: if id == nyawit_extensions::EXAMPLE_AUTH_ID {
            vec![Permission::AuthSign, Permission::VariablesRead]
        } else {
            Vec::new()
        },
        granted_capabilities: Vec::new(),
        pinned_version: None,
        previous_version: None,
        checksum_sha256: None,
        installed_at_unix: None,
    }
}

#[test]
fn installed_switch_persists_and_example_auth_record_survives_sanitize() {
    let mut ui = ExtUiState::default();
    ui.installed
        .register(default_record(
            nyawit_extensions::SNIPPETS_BASIC_ID,
            ExtensionKind::Snippets,
            true,
        ))
        .expect("snippet record");
    ui.installed
        .register(default_record(
            nyawit_extensions::EXAMPLE_AUTH_ID,
            ExtensionKind::Auth,
            true,
        ))
        .expect("auth record");
    // Defaults start enabled; flipping one off persists
    // through the session round-trip, auth record included.
    ui.set_installed_enabled(nyawit_extensions::SNIPPETS_BASIC_ID, false)
        .expect("toggle off");
    let value = serde_json::to_value(&ui).expect("serializes");
    let restored: ExtUiState = serde_json::from_value(value).expect("restores");
    assert!(
        !restored
            .installed(nyawit_extensions::SNIPPETS_BASIC_ID)
            .expect("snippet record kept")
            .enabled,
        "disabled choice persisted"
    );
    assert!(
        restored
            .installed(nyawit_extensions::EXAMPLE_AUTH_ID)
            .expect("auth record kept")
            .enabled,
        "example-auth default stays installed and enabled"
    );
    // And back on again.
    let mut restored = restored;
    restored
        .set_installed_enabled(nyawit_extensions::SNIPPETS_BASIC_ID, true)
        .expect("toggle on");
    assert!(
        restored
            .installed(nyawit_extensions::SNIPPETS_BASIC_ID)
            .expect("record")
            .enabled
    );
}

#[test]
fn sync_example_auth_maps_follows_the_record_fail_closed() {
    let mut overrides = BTreeMap::new();
    let mut grants = BTreeMap::new();
    // Enabled with the declared grant, outside safe mode, healthy: signs.
    let record = default_record(
        nyawit_extensions::EXAMPLE_AUTH_ID,
        ExtensionKind::Auth,
        true,
    );
    sync_example_auth_maps(&mut overrides, &mut grants, Some(&record), false, true);
    assert!(example_auth_enabled(&overrides, &grants));
    // Safe mode forces signing off even when the record is enabled.
    sync_example_auth_maps(&mut overrides, &mut grants, Some(&record), true, true);
    assert!(!example_auth_enabled(&overrides, &grants));
    assert!(grants.is_empty());
    // Corrupt payload forces signing off even outside safe mode.
    sync_example_auth_maps(&mut overrides, &mut grants, Some(&record), false, false);
    assert!(!example_auth_enabled(&overrides, &grants));
    assert!(grants.is_empty());
    // Disabled: off and revoked.
    let record = default_record(
        nyawit_extensions::EXAMPLE_AUTH_ID,
        ExtensionKind::Auth,
        false,
    );
    sync_example_auth_maps(&mut overrides, &mut grants, Some(&record), false, true);
    assert!(!example_auth_enabled(&overrides, &grants));
    assert!(grants.is_empty());
    // Enabled under a stale grant: off, never widened.
    let mut record = default_record(
        nyawit_extensions::EXAMPLE_AUTH_ID,
        ExtensionKind::Auth,
        true,
    );
    record.granted_permissions = vec![Permission::AuthSign];
    sync_example_auth_maps(&mut overrides, &mut grants, Some(&record), false, true);
    assert!(!example_auth_enabled(&overrides, &grants));
    // No record: the built-in opt-in state is untouched.
    overrides.clear();
    sync_example_auth_maps(&mut overrides, &mut grants, None, false, true);
    assert!(overrides.is_empty());
}
#[test]
fn repair_and_auto_update_state_persist() {
    let mut ui = test_ui();
    let id = "dev.nyawit.theme-palm-dusk";
    let plan = ui
        .prepare_install(id, Some(Version::new(1, 0, 0)))
        .expect("prepare v1");
    apply(&mut ui, &plan, false).expect("installed");
    // Repair targets exactly the installed version even
    // though v2 exists; the sweep offers v2 unattended.
    let repair = ui.prepare_repair(id).expect("prepare repair");
    assert_eq!(repair.action, InstallAction::Repair);
    assert_eq!(repair.version, Version::new(1, 0, 0));
    let sweep = ui.auto_update_sweep().expect("sweep");
    assert_eq!(sweep.plans.len(), 1);
    assert_eq!(sweep.plans[0].version, Version::new(2, 0, 0));

    ui.auto_update_last_check_unix = Some(1_700_000_000);
    ui.notified_updates
        .insert((id.to_owned(), Version::new(2, 0, 0)));
    assert!(!ui.is_default());
    let json = serde_json::to_string(&ui).expect("serialise");
    let restored: ExtUiState = serde_json::from_str(&json).expect("restore");
    assert_eq!(restored.auto_update_last_check_unix, Some(1_700_000_000));
    assert_eq!(
        restored.notified_updates, ui.notified_updates,
        "notified versions survive restart, so they are not announced again"
    );
    assert!(restored.corrupt.is_empty(), "health is re-read from disk");
    assert!(restored.maintenance_in_flight.is_empty());
}
