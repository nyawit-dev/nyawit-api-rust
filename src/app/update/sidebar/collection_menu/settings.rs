use super::*;

pub(super) fn info_opened(state: &mut AppState, id: &str) -> Task<Message> {
    state.sidebar.context_menu = None;
    let path =
        item_path(state, id).map_or_else(|| "—".to_owned(), |path| path.display().to_string());
    let (title, mut lines) =
        if let Some(file) = state.sidebar.collection_files.iter().find(|f| f.id == id) {
            (
                file.name.clone(),
                vec![
                    (
                        "Type".to_owned(),
                        match file.kind {
                            CollectionFileKind::App => "App".to_owned(),
                            CollectionFileKind::Js => "JS File".to_owned(),
                        },
                    ),
                    ("Path".to_owned(), path),
                ],
            )
        } else if let Some(group) = state.groups.iter().find(|g| g.id == id) {
            let subtree = workspace::groups_under(state, id);
            let requests = state
                .requests
                .values()
                .flatten()
                .filter(|r| {
                    r.group_id
                        .as_ref()
                        .is_some_and(|g| g == id || subtree.contains(g))
                })
                .count();
            (
                group.name.clone(),
                vec![
                    ("Type".to_owned(), "Folder".to_owned()),
                    ("Requests".to_owned(), requests.to_string()),
                    ("Path".to_owned(), path),
                ],
            )
        } else if let Some(request) = state.requests.values().flatten().find(|r| r.id == id) {
            (
                request.name.clone(),
                vec![
                    ("Type".to_owned(), "Request".to_owned()),
                    ("Method".to_owned(), request.method.as_str().to_owned()),
                    ("URL".to_owned(), request.url.clone()),
                    ("Path".to_owned(), path),
                ],
            )
        } else if let Some(collection) = state.collections.iter().find(|c| c.id == id) {
            (
                collection.name.clone(),
                vec![
                    ("Type".to_owned(), "Collection".to_owned()),
                    ("Path".to_owned(), path),
                ],
            )
        } else {
            state.status_message =
                Some("Info: that item is no longer in the tree.".to_owned());
            return Task::none();
        };
    if let Some(meta) = item_path(state, id).and_then(|p| std::fs::metadata(p).ok())
        && meta.is_file()
    {
        lines.push(("Size".to_owned(), format!("{} bytes", meta.len())));
    }
    state.sidebar.info_dialog = Some(InfoDialog { title, lines });
    Task::none()
}

pub(super) fn settings_opened(state: &mut AppState, id: &str) -> Task<Message> {
    state.sidebar.context_menu = None;
    state.chrome.open_menu = None;
    // Bruno gives a folder its own Docs/Settings (tags included), so
    // the dialog targets the folder when a folder row asked, and the
    // collection when a collection row did.
    let (collection_id, group_id, docs, description, tags, defaults, var_rows) =
        if let Some(collection) = state.collections.iter().find(|c| c.id == id) {
            (
                collection.id.clone(),
                None,
                collection.docs.clone(),
                collection.description.clone(),
                collection.tags.clone(),
                collection.defaults.clone(),
                collection
                    .variables
                    .iter()
                    .map(|(name, value)| {
                        (
                            name.clone(),
                            value.clone(),
                            collection
                                .variable_descriptions
                                .get(name)
                                .cloned()
                                .unwrap_or_default(),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        } else if let Some(group) = state.groups.iter().find(|g| g.id == id) {
            let Some(root) = workspace::root_collection_of(&state.groups, id) else {
                return Task::none();
            };
            (
                root,
                Some(group.id.clone()),
                group.docs.clone(),
                group.description.clone(),
                group.tags.clone(),
                group.defaults.clone(),
                group
                    .defaults
                    .variables
                    .iter()
                    .map(|(name, value)| {
                        (
                            name.clone(),
                            value.clone(),
                            group
                                .defaults
                                .variable_descriptions
                                .get(name)
                                .cloned()
                                .unwrap_or_default(),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        } else {
            state.status_message =
                Some("Settings: that item is no longer in the tree.".to_owned());
            return Task::none();
        };
    state.sidebar.collection_settings = Some(CollectionSettings {
        collection_id,
        group_id,
        tab: SettingsTab::Overview,
        docs_original: docs.clone(),
        docs_editor: iced::widget::text_editor::Content::with_text(&docs),
        docs,
        description,
        tags,
        tag_input: String::new(),
        secret_rows: defaults
            .secret_variables
            .iter()
            .map(|(n, v)| (n.clone(), v.clone()))
            .collect(),
        pre_editor: iced::widget::text_editor::Content::with_text(&defaults.pre_request_script),
        test_editor: iced::widget::text_editor::Content::with_text(&defaults.test_script),
        defaults,
        var_rows,
    });
    Task::none()
}

pub(super) fn settings_field_changed(state: &mut AppState, field: &str, value: String) {
    let Some(settings) = &mut state.sidebar.collection_settings else {
        return;
    };
    let d = &mut settings.defaults;
    let a = &mut d.auth;
    match field {
        "preset_method" => d.preset_method = value,
        "preset_url" => d.preset_url = value,
        "preset_body_type" => d.preset_body_type = value,
        "proxy_mode" => d.proxy_mode = value,
        "proxy_url" => d.proxy_url = value,
        "proxy_no_proxy" => d.proxy_no_proxy = value,
        "client_cert_path" => d.client_cert_path = value,
        "client_key_path" => d.client_key_path = value,
        "ca_cert_path" => d.ca_cert_path = value,
        "bearer_token" => a.bearer_token = value,
        "basic_user" => a.basic_user = value,
        "basic_pass" => a.basic_pass = value,
        "api_key_name" => a.api_key_name = value,
        "api_key_value" => a.api_key_value = value,
        "api_key_location" => {
            a.api_key_location = if value == "query" {
                nyawit_core::domain::request::ApiKeyLocation::Query
            } else {
                nyawit_core::domain::request::ApiKeyLocation::Header
            };
        }
        "cookie_string" => a.cookie_string = value,
        "jwt_secret" => a.jwt_secret = value,
        "jwt_subject" => a.jwt_subject = value,
        "jwt_algo" => a.jwt_algo = value,
        "oauth_token_url" => a.oauth_token_url = value,
        "oauth_auth_url" => a.oauth_auth_url = value,
        "oauth_client_id" => a.oauth_client_id = value,
        "oauth_client_secret" => a.oauth_client_secret = value,
        "oauth_scopes" => a.oauth_scopes = value,
        "oauth_access_token" => a.oauth_access_token = value,
        "oauth_refresh_token" => a.oauth_refresh_token = value,
        "oauth_grant" => a.oauth_grant = value,
        "digest_user" => a.digest_user = value,
        "digest_pass" => a.digest_pass = value,
        "ntlm_user" => a.ntlm_user = value,
        "ntlm_pass" => a.ntlm_pass = value,
        "ntlm_domain" => a.ntlm_domain = value,
        "aws_access_key_id" => a.aws_access_key_id = value,
        "aws_secret_access_key" => a.aws_secret_access_key = value,
        "aws_session_token" => a.aws_session_token = value,
        "aws_service" => a.aws_service = value,
        "aws_region" => a.aws_region = value,
        "aws_profile_name" => a.aws_profile_name = value,
        "oauth1_consumer_key" => a.oauth1_consumer_key = value,
        "oauth1_consumer_secret" => a.oauth1_consumer_secret = value,
        "oauth1_access_token" => a.oauth1_access_token = value,
        "oauth1_access_token_secret" => a.oauth1_access_token_secret = value,
        "oauth1_callback_url" => a.oauth1_callback_url = value,
        "oauth1_signature_method" => a.oauth1_signature_method = value,
        _ => {}
    }
}

pub(super) fn settings_row_changed(
    state: &mut AppState,
    kind: SettingsRowKind,
    index: usize,
    part: usize,
    value: String,
) {
    let Some(settings) = &mut state.sidebar.collection_settings else {
        return;
    };
    match kind {
        SettingsRowKind::Headers => {
            if let Some(row) = settings.defaults.headers.get_mut(index) {
                if part == 0 {
                    row.key = value;
                } else {
                    row.value = value;
                }
            }
        }
        SettingsRowKind::Vars => {
            if let Some(row) = settings.var_rows.get_mut(index) {
                match part {
                    0 => row.0 = value,
                    1 => row.1 = value,
                    _ => row.2 = value,
                }
            }
        }
        SettingsRowKind::Secrets => {
            if let Some(row) = settings.secret_rows.get_mut(index) {
                if part == 0 {
                    row.0 = value;
                } else {
                    row.1 = value;
                }
            }
        }
        SettingsRowKind::Assertions => {
            if let Some(row) = settings.defaults.assertions.get_mut(index) {
                match part {
                    0 => row.expression = value,
                    1 => row.operator = value,
                    _ => row.value = value,
                }
            }
        }
        SettingsRowKind::ProtoFiles => {
            if let Some(row) = settings.defaults.proto_files.get_mut(index) {
                *row = value;
            }
        }
        SettingsRowKind::ProtoDirs => {
            if let Some(row) = settings.defaults.proto_import_dirs.get_mut(index) {
                *row = value;
            }
        }
    }
}

pub(super) fn settings_row_added(state: &mut AppState, kind: SettingsRowKind) {
    let Some(settings) = &mut state.sidebar.collection_settings else {
        return;
    };
    match kind {
        SettingsRowKind::Headers => settings
            .defaults
            .headers
            .push(nyawit_core::domain::request::KeyValue::new_empty()),
        SettingsRowKind::Vars => settings.var_rows.push(Default::default()),
        SettingsRowKind::Secrets => settings.secret_rows.push(Default::default()),
        SettingsRowKind::Assertions => {
            settings
                .defaults
                .assertions
                .push(nyawit_core::domain::collection::Assertion::new(
                    String::new(),
                    "eq".to_owned(),
                    String::new(),
                ));
        }
        SettingsRowKind::ProtoFiles => settings.defaults.proto_files.push(String::new()),
        SettingsRowKind::ProtoDirs => settings.defaults.proto_import_dirs.push(String::new()),
    }
}

pub(super) fn settings_row_removed(state: &mut AppState, kind: SettingsRowKind, index: usize) {
    let Some(settings) = &mut state.sidebar.collection_settings else {
        return;
    };
    match kind {
        SettingsRowKind::Headers if index < settings.defaults.headers.len() => {
            settings.defaults.headers.remove(index);
        }
        SettingsRowKind::Vars if index < settings.var_rows.len() => {
            settings.var_rows.remove(index);
        }
        SettingsRowKind::Secrets if index < settings.secret_rows.len() => {
            settings.secret_rows.remove(index);
        }
        SettingsRowKind::Assertions if index < settings.defaults.assertions.len() => {
            settings.defaults.assertions.remove(index);
        }
        SettingsRowKind::ProtoFiles if index < settings.defaults.proto_files.len() => {
            settings.defaults.proto_files.remove(index);
        }
        SettingsRowKind::ProtoDirs if index < settings.defaults.proto_import_dirs.len() => {
            settings.defaults.proto_import_dirs.remove(index);
        }
        _ => {}
    }
}

pub(super) fn settings_row_toggled(state: &mut AppState, kind: SettingsRowKind, index: usize) {
    let Some(settings) = &mut state.sidebar.collection_settings else {
        return;
    };
    match kind {
        SettingsRowKind::Headers => {
            if let Some(row) = settings.defaults.headers.get_mut(index) {
                row.enabled = !row.enabled;
            }
        }
        SettingsRowKind::Assertions => {
            if let Some(row) = settings.defaults.assertions.get_mut(index) {
                row.enabled = !row.enabled;
            }
        }
        _ => {}
    }
}

pub(super) fn settings_saved(state: &mut AppState) -> Task<Message> {
    let Some(mut settings) = state.sidebar.collection_settings.clone() else {
        return Task::none();
    };
    // Draft -> model defaults: scripts from editors, vars/secrets rows.
    settings.defaults.pre_request_script = settings.pre_editor.text();
    settings.defaults.test_script = settings.test_editor.text();
    let variables: std::collections::BTreeMap<String, String> = settings
        .var_rows
        .iter()
        .filter(|(name, _, _)| !name.trim().is_empty())
        .map(|(name, value, _)| (name.trim().to_owned(), value.clone()))
        .collect();
    let descriptions: std::collections::BTreeMap<String, String> = settings
        .var_rows
        .iter()
        .filter(|(name, _, desc)| !name.trim().is_empty() && !desc.trim().is_empty())
        .map(|(name, _, desc)| (name.trim().to_owned(), desc.clone()))
        .collect();
    settings.defaults.secret_variables = settings
        .secret_rows
        .iter()
        .filter(|(name, _)| !name.trim().is_empty())
        .map(|(name, value)| (name.trim().to_owned(), value.clone()))
        .collect();
    if settings.group_id.is_some() {
        settings.defaults.variables = variables.clone();
        settings.defaults.variable_descriptions = descriptions.clone();
    } else {
        settings.defaults.variables.clear();
        settings.defaults.variable_descriptions.clear();
    }
    settings.defaults.normalize();
    let changed = if let Some(group_id) = &settings.group_id {
        match state.groups.iter_mut().find(|g| &g.id == group_id) {
            Some(group) => {
                let changed = group.docs != settings.docs
                    || group.description != settings.description
                    || group.tags != settings.tags
                    || group.defaults != settings.defaults;
                group.docs.clone_from(&settings.docs);
                group.description.clone_from(&settings.description);
                group.tags.clone_from(&settings.tags);
                group.defaults.clone_from(&settings.defaults);
                changed
            }
            None => false,
        }
    } else {
        match state
            .collections
            .iter_mut()
            .find(|c| c.id == settings.collection_id)
        {
            Some(collection) => {
                let changed = collection.docs != settings.docs
                    || collection.description != settings.description
                    || collection.tags != settings.tags
                    || collection.defaults != settings.defaults
                    || collection.variables != variables
                    || collection.variable_descriptions != descriptions;
                collection.docs.clone_from(&settings.docs);
                collection.description.clone_from(&settings.description);
                collection.tags.clone_from(&settings.tags);
                collection.defaults.clone_from(&settings.defaults);
                collection.variables = variables;
                collection.variable_descriptions = descriptions;
                changed
            }
            None => false,
        }
    };
    if !changed {
        state.status_message =
            Some(crate::i18n::translate("collection.settings.no_changes").to_string());
        return Task::none();
    }
    // Secret values to local app data only; the folder write below
    // carries names with `secret: true` and no values.
    {
        let owner = state
            .folder_collections
            .get(&settings.collection_id)
            .map_or_else(
                || settings.collection_id.clone(),
                |p| p.to_string_lossy().into_owned(),
            );
        let scope = settings.group_id.clone().unwrap_or_default();
        let state_root = crate::app::boot::bruno_state_root(&state.data_dir, &state.workspace_dir);
        if let Err(e) = nyawit_store::collection_secrets::sync(
            &state_root,
            &owner,
            &scope,
            &settings.defaults.secret_variables,
        ) {
            state.status_message = Some(format!("Couldn't save secret values locally: {e}"));
            return Task::none();
        }
    }
    if state
        .folder_collections
        .contains_key(&settings.collection_id)
    {
        match crate::app::boot::write_folder_collection(state, &settings.collection_id) {
            Ok(()) => {
                if let Some(open) = &mut state.sidebar.collection_settings {
                    open.docs_original.clone_from(&open.docs);
                    open.defaults.clone_from(&settings.defaults);
                }
                state.status_message = Some(
                    crate::i18n::translate(if settings.group_id.is_some() {
                        "collection.settings.folder_saved"
                    } else {
                        "collection.settings.saved"
                    })
                    .to_string(),
                );
            }
            Err(e) => {
                state.status_message = Some(format!("Couldn't save: {e}"));
            }
        }
    } else {
        // Native collection: persist through the store.
        if let Some(collection) = state
            .collections
            .iter()
            .find(|c| c.id == settings.collection_id)
            .cloned()
        {
            state.write(vec![nyawit_core::store::Change::PutCollection(collection)]);
        }
        state.status_message =
            Some(crate::i18n::translate("collection.settings.saved").to_string());
    }
    state.session_dirty = true;
    state.session_autosave_pending = true;
    Task::none()
}

pub(super) fn share_proceed(state: &mut AppState) -> Task<Message> {
    let Some(share) = state.sidebar.share_collection.clone() else {
        return Task::none();
    };
    state.sidebar.share_collection = None;
    crate::app::update::import::share_export(state, &share.collection_id, share.format)
}

pub(super) fn share_git_init(state: &mut AppState) -> Task<Message> {
    let Some(share) = &state.sidebar.share_collection else {
        return Task::none();
    };
    let Some(root) = state.folder_collections.get(&share.collection_id).cloned() else {
        state.status_message =
            Some(crate::i18n::tr("Share needs a collection folder on disk").to_owned());
        return Task::none();
    };
    if root.join(".git").exists() {
        state.status_message = Some(format!(
            "{} is already a Git repository — push it and share the repository URL with your team.",
            root.display()
        ));
        return Task::none();
    }
    match crate::services::vcs::init(&root) {
        Ok(()) => {
            state.status_message = Some(format!(
                "Git initialized at {}. Push to GitHub, GitLab, or Bitbucket and share the repository URL with your team.",
                root.display()
            ));
        }
        Err(e) => {
            state.status_message = Some(format!("Couldn't initialize Git: {e}"));
        }
    }
    Task::none()
}

pub(super) fn share_embed_copy(state: &mut AppState) -> Task<Message> {
    let Some(share) = &state.sidebar.share_collection else {
        return Task::none();
    };
    let Some(root) = state.folder_collections.get(&share.collection_id).cloned() else {
        return Task::none();
    };
    match crate::services::vcs::remote_url(&root) {
        Some(remote) => {
            let name = state
                .collections
                .iter()
                .find(|c| c.id == share.collection_id)
                .map_or("Collection", |c| c.name.as_str());
            let markdown = format!(
                "[![Fetch in Bruno](https://fetch.usebruno.com/button.svg)](https://fetch.usebruno.com?url={remote} \"{name}\")"
            );
            state.status_message =
                Some(crate::i18n::tr("Embed button copied to the clipboard").to_owned());
            iced::clipboard::write(markdown)
        }
        None => {
            state.status_message = Some(
                "Creating an embedded 'Fetch in Bruno' button requires a synchronized local and remote Git repository"
                    .to_owned(),
            );
            Task::none()
        }
    }
}

