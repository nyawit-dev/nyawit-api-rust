mod clash;
mod merge;
mod refresh;
#[cfg(test)]
mod source_tests;
mod url;

use std::fmt::Write as _;

use iced::Task;
use nyawit_core::run::SendOptions;
use nyawit_core::store::Change;
use tokio_util::sync::CancellationToken;

use crate::app::AppState;
use crate::message::{AppMsg, ImportMsg, Message, RequestMsg};
use crate::services::import::ImportOutcome;
use crate::services::source::{self, Fetch, Fetched};

pub(super) fn handle(state: &mut AppState, msg: ImportMsg) -> Task<Message> {
    match msg {
        ImportMsg::ImportCollectionFile => {
            state.import_dialog_open = false;
            pick_collection_file()
        }

        ImportMsg::FileDropped(path) => {
            if path.is_dir() {
                return Task::done(Message::Import(ImportMsg::ProjectFolderPicked(Some(path))));
            }
            let file_name = path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            let limit = crate::consts::IMPORT_FILE_LIMIT;
            Task::perform(
                async move {
                    match crate::services::files::read_capped(&path, limit).await {
                        Ok(bytes) => crate::services::import::import_collection(
                            &String::from_utf8_lossy(&bytes),
                        ),
                        Err(e) => Err(e.describe(&file_name, limit)),
                    }
                },
                |outcome| match outcome {
                    Ok(outcome) => Message::Import(ImportMsg::CollectionsImported(outcome)),
                    Err(e) => Message::Import(ImportMsg::Error(e)),
                },
            )
        }

        ImportMsg::ImportCollectionFolder => {
            state.import_dialog_open = false;
            state.chrome.open_menu = None;
            state.sidebar.context_menu = None;
            pick_project_folder()
        }

        ImportMsg::ProjectFolderPicked(Some(path)) => {
            // A workspace, or a legacy `.bru` collection, opens in
            // place through the same flow as Open workspace… — the
            // migration dialog asks first, and "open without
            // migrating" works. Importing it as a project folder
            // instead read none of its `.bru` files and failed with
            // "holds no importable requests". A `.bru` folder with no
            // `bruno.json` marker is not a Bruno collection to open in
            // place, so it imports as a copy below, source untouched.
            if nyawit_store::bruno_workspace::is_workspace(&path)
                || (nyawit_store::collection_folder::is_legacy_bru_folder(&path)
                    && nyawit_store::collection_folder::is_collection_folder(&path))
            {
                Task::done(Message::Workspace(
                    crate::message::WorkspaceMsg::FolderPickedForOpen(Some(path)),
                ))
            } else {
                import_project_folder(path)
            }
        }
        ImportMsg::ProjectFolderPicked(None) => Task::none(),

        ImportMsg::OpenExportDialog(col_id) => {
            state.export_dialog_collection = Some(col_id);
            state.sidebar.export_include_secrets = false;
            state.sidebar.context_menu = None;
            Task::none()
        }

        ImportMsg::ExportIncludeSecretsToggled => {
            state.sidebar.export_include_secrets = !state.sidebar.export_include_secrets;
            Task::none()
        }

        ImportMsg::CloseExportDialog => {
            state.export_dialog_collection = None;
            Task::none()
        }

        ImportMsg::ExportCollectionNyawit(col_id) => {
            export_collection(state, &col_id, Format::Nyawit)
        }
        ImportMsg::ExportCollection(col_id) => export_collection(state, &col_id, Format::Postman),
        ImportMsg::ExportCollectionBrunoYaml(col_id) => {
            export_collection(state, &col_id, Format::BrunoYaml)
        }
        ImportMsg::ExportCollectionProject(col_id) => {
            export_collection(state, &col_id, Format::Project)
        }
        ImportMsg::ImportWithExtension(ext_id) => {
            state.import_dialog_open = false;
            let Some((_, granted)) = state
                .active_importer_extensions()
                .into_iter()
                .find(|(id, _)| id == &ext_id)
            else {
                state.status_message = Some(format!("Importer extension {ext_id} is not active"));
                return Task::none();
            };
            let ext_dir = state.data_dir.join("extensions");
            pick_collection_file_with_extension(ext_dir, ext_id, granted)
        }
        ImportMsg::ExportWithExtension {
            collection_id,
            extension_id,
        } => export_collection_with_extension(state, &collection_id, &extension_id),

        ImportMsg::GenerateDocs(col_id) => generate_docs(state, &col_id),

        ImportMsg::ExportAllCollections => {
            let ids: Vec<String> = state.collections.iter().map(|c| c.id.clone()).collect();
            for id in &ids {
                crate::app::lazy::ensure_collection(state, id);
            }
            let all: Vec<crate::domain::group::ImportedCollection> = state
                .collections
                .iter()
                .map(|c| crate::app::tree::collection_from_state(state, c))
                .collect();
            if all.is_empty() {
                state.status_message =
                    Some(crate::i18n::tr("Nothing to export — no collections yet").to_owned());
                return Task::none();
            }
            let yaml = crate::services::import::native_export_all(
                &all,
                crate::services::import::ExportOptions::default(),
            );
            let file_name = "nyawit-collections.yml".to_owned();
            save_text(file_name, "Export All Collections", "YAML", &["yml"], yaml)
        }

        ImportMsg::SampleRequested => Task::batch([
            Task::done(Message::Request(RequestMsg::UrlChanged(
                crate::ui::start::SAMPLE_URL.to_owned(),
            ))),
            Task::done(Message::Request(RequestMsg::Send)),
        ]),

        ImportMsg::CollectionsImported(outcome) => {
            add(state, outcome);
            Task::none()
        }

        ImportMsg::ClashResolved(choice) => {
            clash::resolve(state, choice);
            Task::none()
        }

        ImportMsg::ExportDone(path) => {
            state.status_message = Some(format!("Exported to {path}"));
            Task::none()
        }

        ImportMsg::ExportFailed(e) => {
            state.status_message = Some(format!("Export failed: {e}"));
            Task::none()
        }

        ImportMsg::Error(e) => {
            state.status_message = Some(format!("Import error: {e}"));
            Task::none()
        }

        ImportMsg::Url(msg) => url::handle(state, msg),
        ImportMsg::Refresh(msg) => refresh::handle(state, msg),
    }
}

fn add(state: &mut AppState, mut outcome: ImportOutcome) {
    // Trust warning: an imported collection is code, not just data.
    // Scripts run on send, and per-request network settings can
    // weaken TLS or reroute traffic — say so in the import summary
    // instead of letting the first send discover it.
    let mut scripted = 0usize;
    let mut weakened_tls = 0usize;
    let mut proxied = 0usize;
    for collection in &outcome.collections {
        if !collection.collection.defaults.pre_request_script.trim().is_empty()
            || !collection.collection.defaults.test_script.trim().is_empty()
        {
            scripted += 1;
        }
        for request in collection.all_requests() {
            if !request.pre_request_script.trim().is_empty()
                || !request.test_script.trim().is_empty()
            {
                scripted += 1;
            }
            if request.network.verify_tls == Some(false) {
                weakened_tls += 1;
            }
            if request.network.proxy.is_some() {
                proxied += 1;
            }
        }
    }
    if scripted > 0 {
        outcome.warnings.insert(
            0,
            format!(
                "TRUST: this import carries scripts ({scripted} place(s)) that will run when requests are sent — review them before sending"
            ),
        );
    }
    if weakened_tls > 0 {
        outcome.warnings.insert(
            0,
            format!(
                "TRUST: {weakened_tls} imported request(s) disable TLS verification (verifyTls: false)"
            ),
        );
    }
    if proxied > 0 {
        outcome.warnings.insert(
            0,
            format!("TRUST: {proxied} imported request(s) carry their own proxy setting"),
        );
    }
    outcome.log_warnings();
    let bruno = crate::app::boot::bruno_workspace_writable(state);
    let mut added_global_env = false;
    let seed = state.workspace_dir.to_string_lossy().replace('\\', "/");
    for mut env in outcome.environments {
        if state.environments.iter().any(|e| e.name == env.name) {
            continue;
        }
        // The seeded global environment is always present but inactive, so
        // "no environment yet" means none active, not an empty list.
        env.is_active = !state.environments.iter().any(|e| e.is_active);
        if bruno {
            env.id = nyawit_store::collection_folder::stable_id(&format!(
                "environment:{seed}:{}",
                env.name
            ));
            state
                .folder_environments
                .insert(env.id.clone(), state.workspace_dir.clone());
            added_global_env = true;
        } else {
            state.write(vec![Change::PutEnvironment(env.clone())]);
        }
        state.environments.push(env);
    }
    crate::app::boot::sync_env_secrets(state);
    if added_global_env {
        let globals: Vec<_> = state
            .environments
            .iter()
            .filter(|env| state.folder_environments.get(&env.id) == Some(&state.workspace_dir))
            .cloned()
            .collect();
        if let Err(e) =
            nyawit_store::bruno_workspace::write_global_environments(&state.workspace_dir, &globals)
        {
            log::error!("couldn't write imported workspace environments: {e}");
        }
    }
    if !outcome.cookies.is_empty() {
        let mut jar = state.cookie_jar.snapshot();
        for cookie in outcome.cookies {
            jar.upsert(cookie);
        }
        state.cookie_jar.replace(jar);
    }
    clash::add(state, outcome.collections, 0, outcome.warnings);
}

/// Fetches `what` off the UI thread with the app's HTTP client, so its TLS
/// settings and timeout apply, `{{variables}}` from the active environment
/// and bodies capped like imported files. `done` wraps the outcome unless
/// `cancel` fires first.
fn fetch_source(
    state: &AppState,
    what: Fetch,
    cancel: CancellationToken,
    done: impl FnOnce(Result<Fetched, String>) -> Message + Send + 'static,
) -> Task<Message> {
    let client = match state.http() {
        Ok(client) => client.clone(),
        Err(e) => return Task::done(done(Err(format!("Couldn't set up the HTTP client: {e}")))),
    };
    let transport = state.transport(client);
    let env = state.active_env_for_resolve();
    let options = SendOptions {
        host_guard: None,
        timeout: state.request_timeout(),
        body_limit: crate::consts::IMPORT_FILE_LIMIT,
        retry: nyawit_core::retry::RetryPolicy::default(),
        cancel: Default::default(),
        on_progress: None,
        spool_dir: None,
    };
    Task::perform(
        async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => None,
                outcome = source::fetch(&transport, what, env.as_ref(), &options) => Some(outcome),
            }
        },
        move |outcome| outcome.map_or(Message::App(AppMsg::Noop), done),
    )
}

#[derive(Debug, Clone, Copy)]
enum Format {
    Postman,
    Nyawit,
    BrunoYaml,
    Project,
}

/// Import raw file bytes using an active `importer` WASM extension, returning
/// the resulting Nyawit collection JSON.
pub(crate) fn import_with_extension(
    extensions_dir: &std::path::Path,
    id: &str,
    granted: &[nyawit_extensions::Permission],
    bytes: &[u8],
    filename: &str,
) -> Result<String, String> {
    nyawit_extensions::load_importer_from_dir(extensions_dir, id, granted)
        .and_then(|ext| ext.import_collection(bytes, filename))
        .map_err(|e| format!("Importer extension {id} failed: {e}"))
}

/// Export Nyawit collection JSON using an active `exporter` WASM
/// extension. The host redacts secrets out of the JSON before the
/// guest sees it (see `nyawit_extensions::redact_collection_json`);
/// `secret_values` are the resolved secrets the document itself may
/// not name, scrubbed wherever they occur.
pub(crate) fn export_with_extension(
    extensions_dir: &std::path::Path,
    id: &str,
    granted: &[nyawit_extensions::Permission],
    collection_json: &str,
    secret_values: &[String],
) -> Result<Vec<u8>, String> {
    let secret_refs: Vec<&str> = secret_values.iter().map(String::as_str).collect();
    nyawit_extensions::load_exporter_from_dir(extensions_dir, id, granted)
        .and_then(|ext| ext.export_collection(collection_json, &secret_refs))
        .map_err(|e| format!("Exporter extension {id} failed: {e}"))
}

fn pick_collection_file_with_extension(
    ext_dir: std::path::PathBuf,
    ext_id: String,
    granted: Vec<nyawit_extensions::Permission>,
) -> Task<Message> {
    Task::perform(
        async move {
            let file = rfd::AsyncFileDialog::new()
                .set_title(format!("Import with extension {ext_id}"))
                .pick_file()
                .await?;
            let limit = crate::consts::IMPORT_FILE_LIMIT;
            let filename = file.file_name();
            let bytes = match crate::services::files::read_capped(file.path(), limit).await {
                Ok(b) => b,
                Err(e) => return Some(Err(e.describe(&filename, limit))),
            };
            let converted = tokio::task::spawn_blocking(move || {
                import_with_extension(&ext_dir, &ext_id, &granted, &bytes, &filename)
            })
            .await
            .map_err(|e| format!("Importer task failed: {e}"))
            .and_then(|r| r);
            Some(converted.and_then(|json| crate::services::import::import_collection(&json)))
        },
        |outcome| match outcome {
            Some(Ok(outcome)) => Message::Import(ImportMsg::CollectionsImported(outcome)),
            Some(Err(e)) => Message::Import(ImportMsg::Error(e)),
            None => Message::App(AppMsg::Noop),
        },
    )
}

fn export_collection_with_extension(
    state: &mut AppState,
    col_id: &str,
    ext_id: &str,
) -> Task<Message> {
    crate::app::lazy::ensure_collection(state, col_id);
    state.export_dialog_collection = None;
    let Some((_, granted)) = state
        .active_exporter_extensions()
        .into_iter()
        .find(|(id, _)| id == ext_id)
    else {
        state.status_message = Some(format!("Exporter extension {ext_id} is not active"));
        return Task::none();
    };
    let Some(collection) = state.collections.iter().find(|c| c.id == col_id) else {
        return Task::none();
    };
    let name = collection.name.clone();
    let imported = crate::app::tree::collection_from_state(state, collection);
    let environments: Vec<_> = state
        .scoped_environments(Some(col_id))
        .into_iter()
        .cloned()
        .collect();
    // A third-party WASM exporter guest never receives plain
    // secrets: the include-secrets choice applies to the built-in
    // exporters only, so it is forced off here, and the host
    // redacts the JSON again before the guest sees it. The known
    // secret values ride along only so the host can scrub them.
    let options = crate::services::import::ExportOptions {
        include_secrets: false,
    };
    let collection_json = crate::services::import::postman::export_with_environments(
        &imported,
        &environments,
        options,
    );
    let mut secret_values: Vec<String> = environments
        .iter()
        .flat_map(|env| crate::app::request_ops::env_secret_values(Some(env)))
        .collect();
    secret_values.extend(
        imported
            .collection
            .defaults
            .secret_variables
            .values()
            .filter(|value| !value.is_empty())
            .cloned(),
    );
    let ext_dir = state.data_dir.join("extensions");
    let ext_id = ext_id.to_owned();
    Task::perform(
        async move {
            let file = rfd::AsyncFileDialog::new()
                .set_file_name(format!("{name}.export"))
                .set_title(format!("Export with extension {ext_id}"))
                .save_file()
                .await?;
            let path = file.path().to_path_buf();
            let bytes = tokio::task::spawn_blocking(move || {
                export_with_extension(
                    &ext_dir,
                    &ext_id,
                    &granted,
                    &collection_json,
                    &secret_values,
                )
            })
            .await
            .map_err(|e| format!("Exporter task failed: {e}"))
            .and_then(|r| r);
            let bytes = match bytes {
                Ok(b) => b,
                Err(e) => return Some(Err(e)),
            };
            let written = write_atomically(&path, &bytes);
            Some(
                written
                    .map(|()| path.display().to_string())
                    .map_err(|e| format!("{}: {e}", path.display())),
            )
        },
        |outcome| match outcome {
            Some(Ok(path)) => Message::Import(ImportMsg::ExportDone(path)),
            Some(Err(e)) => Message::Import(ImportMsg::ExportFailed(e)),
            None => Message::App(AppMsg::Noop),
        },
    )
}

/// Closes the Export dialog and saves the collection in `format`, with
/// secrets only when the dialog's switch was on. The project format asks
/// for a folder; the rest are single files.
fn export_collection(state: &mut AppState, col_id: &str, format: Format) -> Task<Message> {
    // An export carries every request: load the whole collection first.
    crate::app::lazy::ensure_collection(state, col_id);
    state.export_dialog_collection = None;
    let Some(collection) = state.collections.iter().find(|c| c.id == col_id) else {
        return Task::none();
    };
    let name = collection.name.clone();
    let imported = crate::app::tree::collection_from_state(state, collection);
    // Only this collection's environments (plus the workspace
    // globals) ride along: another collection's folder environments
    // — secrets included — are not this export's to carry.
    let environments: Vec<_> = state
        .scoped_environments(Some(col_id))
        .into_iter()
        .cloned()
        .collect();
    let options = crate::services::import::ExportOptions {
        include_secrets: state.sidebar.export_include_secrets,
    };
    match format {
        Format::Postman => save_json(
            format!("{name}.postman_collection.json"),
            "Export Postman Collection",
            crate::services::import::postman::export_with_environments(
                &imported,
                &environments,
                options,
            ),
        ),
        Format::Nyawit => save_text(
            format!("{name}.nyawit.yml"),
            "Export Nyawit API Collection",
            "YAML",
            &["yml"],
            crate::services::import::native_export(&imported, options),
        ),
        Format::BrunoYaml => save_text(
            format!("{name}.yml"),
            "Export Bruno OpenCollection",
            "YAML",
            &["yml", "yaml"],
            crate::services::import::export_yaml_with_environments(
                &imported,
                &environments,
                options,
            ),
        ),
        Format::Project => save_project_tree(nyawit_formats::import::project::export_project(
            &imported,
            &environments,
            options,
        )),
    }
}

/// Ask for a folder and write the Nyawit project tree directly under it.
///
/// The picked folder may already exist and be empty or not: a file whose
/// relative path matches one in `files` is overwritten (atomically, like
/// every export here), and files matching nothing are left alone.
fn save_project_tree(files: Vec<(String, String)>) -> Task<Message> {
    Task::perform(
        async move {
            let folder = rfd::AsyncFileDialog::new()
                .set_title("Export Nyawit Project — choose a folder")
                .pick_folder()
                .await?;
            let root = folder.path().to_path_buf();
            let root_for_msg = root.clone();
            let count = files.len();
            let written = tokio::task::spawn_blocking(move || write_tree(&root, &files))
                .await
                .map_err(std::io::Error::other)
                .and_then(|r| r);
            Some(
                written
                    .map(|written| {
                        format!("{} ({written} of {count} files)", root_for_msg.display())
                    })
                    .map_err(|e| format!("Nyawit project export: {e}")),
            )
        },
        |outcome| match outcome {
            Some(Ok(path)) => Message::Import(ImportMsg::ExportDone(path)),
            Some(Err(e)) => Message::Import(ImportMsg::ExportFailed(e)),
            None => Message::App(AppMsg::Noop),
        },
    )
}

/// Writes each `(relative, content)` pair under `root`, creating parent
/// directories. A relative path that is absolute or escapes `root` via
/// `..` is refused rather than written outside the picked folder.
fn write_tree(root: &std::path::Path, files: &[(String, String)]) -> std::io::Result<usize> {
    let mut written = 0;
    for (relative, content) in files {
        let relative = std::path::Path::new(relative);
        let escapes = relative.is_absolute()
            || relative
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir));
        if escapes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "refusing to write outside the folder: {}",
                    relative.display()
                ),
            ));
        }
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_atomically(&path, content.as_bytes())?;
        written += 1;
    }
    Ok(written)
}

#[cfg(test)]
/// The collection's name and its export as one string, for tests and
/// secret-stripping checks.
fn exported(state: &AppState, col_id: &str, format: Format) -> Option<(String, String)> {
    let collection = state.collections.iter().find(|c| c.id == col_id)?;
    let imported = crate::app::tree::collection_from_state(state, collection);
    let environments: Vec<_> = state
        .scoped_environments(Some(col_id))
        .into_iter()
        .cloned()
        .collect();
    let options = crate::services::import::ExportOptions {
        include_secrets: state.sidebar.export_include_secrets,
    };
    let text = match format {
        Format::Postman => crate::services::import::postman::export_with_environments(
            &imported,
            &environments,
            options,
        ),
        Format::Nyawit => crate::services::import::native_export(&imported, options),
        Format::BrunoYaml => crate::services::import::export_yaml_with_environments(
            &imported,
            &environments,
            options,
        ),
        Format::Project => {
            nyawit_formats::import::project::export_project(&imported, &environments, options)
                .into_iter()
                .map(|(path, content)| format!("{path}\n{content}"))
                .collect::<Vec<_>>()
                .join("\n")
        }
    };
    Some((collection.name.clone(), text))
}

/// Bruno's Share ▸ Export ▸ Proceed: the four cards Bruno offers.
/// Secrets follow the export rule (blanked) in every format.
pub(super) fn share_export(
    state: &mut AppState,
    col_id: &str,
    format: crate::state::sidebar::ShareFormat,
) -> Task<Message> {
    use crate::state::sidebar::ShareFormat;
    crate::app::lazy::ensure_collection(state, col_id);
    let Some(collection) = state.collections.iter().find(|c| c.id == col_id) else {
        return Task::none();
    };
    let name = collection.name.clone();
    let imported = crate::app::tree::collection_from_state(state, collection);
    let environments: Vec<_> = state
        .scoped_environments(Some(col_id))
        .into_iter()
        .cloned()
        .collect();
    let options = crate::services::import::ExportOptions::default();
    match format {
        ShareFormat::Zip => {
            let mut files = crate::services::import::export_opencollection_tree(
                &imported,
                &environments,
                options,
            );
            // App and JS files ride along, as they do in Bruno's ZIP.
            if let Some(root) = state.folder_collections.get(col_id) {
                for entry in nyawit_store::collection_folder::scan_collection_files(root) {
                    if let Ok(text) = std::fs::read_to_string(root.join(&entry.relative))
                        && !files.iter().any(|(path, _)| path == &entry.relative)
                    {
                        files.push((entry.relative, text));
                    }
                }
            }
            save_zip(format!("{name}.zip"), files)
        }
        ShareFormat::SingleYaml => save_text(
            format!("{name}.yml"),
            "Export Bruno OpenCollection",
            "YAML",
            &["yml", "yaml"],
            crate::services::import::export_yaml_with_environments(
                &imported,
                &environments,
                options,
            ),
        ),
        ShareFormat::Postman => save_json(
            format!("{name}.postman_collection.json"),
            "Export Postman Collection",
            crate::services::import::postman::export_with_environments(
                &imported,
                &environments,
                options,
            ),
        ),
        ShareFormat::OpenApi => save_text(
            format!("{name}.openapi.yml"),
            "Export OpenAPI Specification",
            "YAML",
            &["yml", "yaml"],
            crate::services::import::openapi_export_yaml(&imported, options),
        ),
    }
}

fn save_zip(file_name: String, files: Vec<(String, String)>) -> Task<Message> {
    Task::perform(
        async move {
            let file = rfd::AsyncFileDialog::new()
                .set_file_name(&file_name)
                .add_filter("ZIP", &["zip"])
                .set_title("Export Bruno Collection (ZIP)")
                .save_file()
                .await?;
            let path = file.path().to_path_buf();
            let written = tokio::task::spawn_blocking({
                let path = path.clone();
                move || write_zip(&path, &files)
            })
            .await
            .map_err(std::io::Error::other)
            .and_then(|r| r);
            Some(
                written
                    .map(|()| path.display().to_string())
                    .map_err(|e| format!("{}: {e}", path.display())),
            )
        },
        |outcome| match outcome {
            Some(Ok(path)) => Message::Import(ImportMsg::ExportDone(path)),
            Some(Err(e)) => Message::Import(ImportMsg::ExportFailed(e)),
            None => Message::App(AppMsg::Noop),
        },
    )
}

fn write_zip(path: &std::path::Path, files: &[(String, String)]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut bytes = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut bytes));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (relative, content) in files {
            zip.start_file(relative, options)
                .map_err(std::io::Error::other)?;
            zip.write_all(content.as_bytes())?;
        }
        zip.finish().map_err(std::io::Error::other)?;
    }
    write_atomically(path, &bytes)
}

/// Bruno's Generate Docs from the collection menu: the whole
/// collection plus the environments scoped to it, as one standalone
/// HTML page. Credentials are masked by the generator itself — the
/// export dialog's include-secrets switch never applies here.
fn generate_docs(state: &mut AppState, col_id: &str) -> Task<Message> {
    crate::app::lazy::ensure_collection(state, col_id);
    state.sidebar.context_menu = None;
    state.chrome.open_menu = None;
    let Some(collection) = state.collections.iter().find(|c| c.id == col_id) else {
        state.status_message =
            Some("Generate Docs: that collection is no longer in the tree.".to_owned());
        return Task::none();
    };
    let name = collection.name.clone();
    // The save picker is the only other feedback, and where it cannot
    // appear (no portal/headless) the click looked dead. ExportDone /
    // ExportFailed replace this line with the outcome.
    state.status_message = Some(format!(
        "Generate Docs for '{name}': choose where to save the HTML page…"
    ));
    let imported = crate::app::tree::collection_from_state(state, collection);
    let environments: Vec<_> = state
        .scoped_environments(Some(col_id))
        .into_iter()
        .cloned()
        .collect();
    let page = nyawit_formats::docs::generate(&[imported], &environments);
    save_text(
        format!("{name}-documentation.html"),
        "Generate Docs",
        "HTML",
        &["html"],
        page,
    )
}

/// Extensions the Import-collection picker offers. A single `.bru`
/// request file imports as a copy into the workspace (the source file
/// is only read), like every other collection file here.
const COLLECTION_FILE_EXTENSIONS: [&str; 4] = ["json", "yml", "yaml", "bru"];

fn pick_collection_file() -> Task<Message> {
    Task::perform(
        async {
            let file = rfd::AsyncFileDialog::new()
                .add_filter("Bruno | JSON | YAML", &COLLECTION_FILE_EXTENSIONS)
                .set_title(crate::i18n::tr(
                    "Import a collection (Bruno, Postman, OpenAPI, HTTPie or Nyawit API)",
                ))
                .pick_file()
                .await?;
            let limit = crate::consts::IMPORT_FILE_LIMIT;
            Some(
                match crate::services::files::read_capped(file.path(), limit).await {
                    Ok(bytes) => {
                        crate::services::import::import_collection(&String::from_utf8_lossy(&bytes))
                    }
                    Err(e) => Err(e.describe(&file.file_name(), limit)),
                },
            )
        },
        |outcome| match outcome {
            Some(Ok(outcome)) => Message::Import(ImportMsg::CollectionsImported(outcome)),
            Some(Err(e)) => Message::Import(ImportMsg::Error(e)),
            None => Message::App(AppMsg::Noop),
        },
    )
}

/// The most text files an opened project folder may hand the importer.
const PROJECT_MAX_FILES: usize = 2000;
/// A single project file past this size is skipped, never read whole.
const PROJECT_MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
/// Extensions a project folder may contribute: the Nyawit native files
/// (`.nyawit.yml`, environments), the `OpenCollection` YAML trees, and
/// legacy Bruno `.bru` requests. Legacy `.nyawit.json` files still
/// qualify through `json`. Anything else (README, images, binaries)
/// never reaches the importer.
const PROJECT_EXTENSIONS: [&str; 5] = ["json", "yml", "yaml", "toml", "bru"];
/// Directory names never descended into, whatever they hold.
const PROJECT_SKIPPED_DIRS: [&str; 3] = [".git", "node_modules", "target"];

/// Ask for a project folder. What opens it is decided once the folder
/// is known ([`ImportMsg::ProjectFolderPicked`]): a workspace or a
/// legacy `.bru` collection opens in place, anything else imports.
fn pick_project_folder() -> Task<Message> {
    Task::perform(
        async {
            rfd::AsyncFileDialog::new()
                .set_title(crate::i18n::tr("Open Nyawit Project folder"))
                .pick_folder()
                .await
                .map(|folder| folder.path().to_path_buf())
        },
        |picked| Message::Import(ImportMsg::ProjectFolderPicked(picked)),
    )
}

/// Read a picked project folder (bounded, off the UI thread) and
/// import what `nyawit_formats::import::project` makes of it, exactly
/// like a picked collection file: same outcome, same clash handling
/// via [`ImportMsg::CollectionsImported`].
fn import_project_folder(root: std::path::PathBuf) -> Task<Message> {
    Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                let (files, skipped) = read_project_folder_reported(&root)?;
                let mut outcome = nyawit_formats::import::project::import_project(&files)?;
                // Caps and skips are reported, never silent: the
                // summary names what did not come in.
                outcome.warnings.extend(skipped);
                Ok(outcome)
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|outcome| outcome)
        },
        |outcome| match outcome {
            Ok(outcome) => Message::Import(ImportMsg::CollectionsImported(outcome)),
            Err(e) => Message::Import(ImportMsg::Error(e)),
        },
    )
}

/// Every project text file under `root` as `(relative path, text)` pairs —
/// relative with `/` separators, the shape the formats importer expects —
/// bounded by [`PROJECT_MAX_FILES`] and [`PROJECT_MAX_FILE_BYTES`]. Only a
/// failure to read `root` itself is an error; an unreadable entry below it
/// is skipped, as are symlinks (a link could leave the picked folder).
fn read_project_folder_reported(
    root: &std::path::Path,
) -> Result<(Vec<(String, String)>, Vec<String>), String> {
    collect_project_files_reported(root, PROJECT_MAX_FILES, PROJECT_MAX_FILE_BYTES)
}

fn collect_project_files(
    root: &std::path::Path,
    max_files: usize,
    max_bytes: usize,
) -> Result<Vec<(String, String)>, String> {
    Ok(collect_project_files_reported(root, max_files, max_bytes)?.0)
}

/// [`collect_project_files`] plus a named report of everything
/// skipped: past the file cap, past the size cap, not UTF-8, or
/// a symlink. Names are capped; the rest are counted.
fn collect_project_files_reported(
    root: &std::path::Path,
    max_files: usize,
    max_bytes: usize,
) -> Result<(Vec<(String, String)>, Vec<String>), String> {
    let mut files = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut skipped_total = 0usize;
    fn note(skipped: &mut Vec<String>, total: &mut usize, what: String) {
        *total += 1;
        if skipped.len() < 20 {
            skipped.push(what);
        }
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if dir == root => {
                return Err(format!("Couldn't read {}: {e}", dir.display()));
            }
            Err(e) => {
                note(
                    &mut skipped,
                    &mut skipped_total,
                    format!("skipped unreadable folder {}: {e}", dir.display()),
                );
                continue;
            }
        };
        let mut entries: Vec<std::fs::DirEntry> = entries.flatten().collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        let mut subdirs = Vec::new();
        for entry in entries {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if file_type.is_symlink() {
                if is_project_file(&path) || path.is_dir() {
                    note(
                        &mut skipped,
                        &mut skipped_total,
                        format!("skipped symlink {}", path.display()),
                    );
                }
                continue;
            }
            if file_type.is_dir() {
                if !is_skipped_project_dir(&entry.file_name().to_string_lossy()) {
                    subdirs.push(path);
                }
            } else if file_type.is_file() && is_project_file(&path) {
                if files.len() >= max_files {
                    note(
                        &mut skipped,
                        &mut skipped_total,
                        format!(
                            "skipped {}: import cap of {max_files} files reached",
                            path.display()
                        ),
                    );
                    continue;
                }
                match read_project_file(root, &path, max_bytes) {
                    Some(pair) => files.push(pair),
                    None => note(
                        &mut skipped,
                        &mut skipped_total,
                        format!(
                            "skipped {}: larger than {max_bytes} bytes or not UTF-8 text",
                            path.display()
                        ),
                    ),
                }
            }
        }
        subdirs.reverse();
        stack.extend(subdirs);
    }
    if skipped_total > skipped.len() {
        skipped.push(format!(
            "… and {} more skipped files",
            skipped_total - skipped.len()
        ));
    }
    Ok((files, skipped))
}

/// One file's `(relative path, text)`, or `None` when it is not a project
/// text file, is past `max_bytes` (checked before and while reading, so a
/// growing file is still bounded), or is not UTF-8.
fn read_project_file(
    root: &std::path::Path,
    path: &std::path::Path,
    max_bytes: usize,
) -> Option<(String, String)> {
    use std::io::Read as _;

    if !is_project_file(path) {
        return None;
    }
    let claimed = std::fs::metadata(path).map_or(u64::MAX, |m| m.len());
    if claimed > max_bytes as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > max_bytes {
        return None;
    }
    let relative = project_relative_path(root, path)?;
    Some((relative, String::from_utf8(bytes).ok()?))
}

/// Whether `path` carries a project extension (case-insensitive).
fn is_project_file(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            PROJECT_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

/// Whether a directory named `name` is never descended into.
fn is_skipped_project_dir(name: &str) -> bool {
    PROJECT_SKIPPED_DIRS
        .iter()
        .any(|skipped| name.eq_ignore_ascii_case(skipped))
}

/// `path` under `root` as a `/`-separated relative path, on every OS.
fn project_relative_path(root: &std::path::Path, path: &std::path::Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    if relative.as_os_str().is_empty() {
        return None;
    }
    Some(
        relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// Warnings listed in the import summary; the rest are counted.
const WARNINGS_LISTED: usize = 3;

/// "Imported 12 requests · 2 warnings: …", naming what didn't carry over.
fn import_summary(requests: usize, warnings: &[String]) -> String {
    let mut summary = format!(
        "Imported {requests} request{}",
        if requests == 1 { "" } else { "s" }
    );
    if warnings.is_empty() {
        return summary;
    }
    let s = if warnings.len() == 1 { "" } else { "s" };
    let _ = write!(summary, " · {} warning{s}: ", warnings.len());
    summary.push_str(&nyawit_core::text::listed(warnings, WARNINGS_LISTED));
    summary
}

/// Ask where to save `json`, write it, and report the outcome. Cancelling
/// the dialog is silent; a failed write is reported, never shown as success.
fn save_json(file_name: String, title: &'static str, json: String) -> Task<Message> {
    save_text(file_name, title, "JSON", &["json"], json)
}

fn save_text(
    file_name: String,
    title: &'static str,
    filter_name: &'static str,
    extensions: &'static [&'static str],
    json: String,
) -> Task<Message> {
    Task::perform(
        async move {
            let file = rfd::AsyncFileDialog::new()
                .set_file_name(&file_name)
                .add_filter(filter_name, extensions)
                .set_title(title)
                .save_file()
                .await?;
            let path = file.path().to_path_buf();
            let written = tokio::task::spawn_blocking({
                let path = path.clone();
                move || write_atomically(&path, json.as_bytes())
            })
            .await
            .map_err(std::io::Error::other)
            .and_then(|r| r);
            Some(
                written
                    .map(|()| path.display().to_string())
                    .map_err(|e| format!("{}: {e}", path.display())),
            )
        },
        |outcome| match outcome {
            Some(Ok(path)) => Message::Import(ImportMsg::ExportDone(path)),
            Some(Err(e)) => Message::Import(ImportMsg::ExportFailed(e)),
            None => Message::App(AppMsg::Noop),
        },
    )
}

/// Writes beside `path`, then renames over it, so a failed write never
/// destroys the file being replaced.
fn write_atomically(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let result = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        // Best effort: the write error is the one worth reporting.
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{import_summary, write_atomically, write_tree};
    use crate::services::import::ImportOutcome;
    use crate::test_support::TempDir;

    #[test]
    fn the_import_summary_names_what_did_not_carry_over() {
        let clean: ImportOutcome = vec![crate::test_support::sample_collection()].into();
        let requests = clean.collections[0].all_requests().len();
        assert_eq!(
            import_summary(requests, &[]),
            format!("Imported {requests} requests")
        );
        let warnings = [
            "PROPFIND imported as GET".to_owned(),
            "Digest auth isn't supported".to_owned(),
        ];
        assert_eq!(
            import_summary(requests, &warnings),
            format!(
                "Imported {requests} requests · 2 warnings: PROPFIND imported as GET; Digest auth isn't supported"
            )
        );
        let many: Vec<String> = (1..=5).map(|i| format!("w{i}")).collect();
        assert!(import_summary(requests, &many).ends_with("w1; w2; w3; and 2 more"));
    }

    #[test]
    fn secrets_leave_with_an_export_only_when_the_switch_is_on() {
        let dir = TempDir::new("export-secrets");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let mut collection = crate::test_support::sample_collection();
        collection.requests[0].auth_type = crate::domain::request::AuthType::Bearer;
        collection.requests[0].bearer_token = "s3cret-token".into();
        crate::app::tree::insert_collection(&mut state, collection);
        let id = state.collections[0].id.clone();
        let send = |state: &mut crate::app::AppState, msg| {
            let _ = crate::app::update::update(state, crate::message::Message::Import(msg));
        };
        send(&mut state, super::ImportMsg::OpenExportDialog(id.clone()));
        for format in [
            super::Format::Postman,
            super::Format::Nyawit,
            super::Format::BrunoYaml,
            super::Format::Project,
        ] {
            assert!(
                !super::exported(&state, &id, format)
                    .unwrap()
                    .1
                    .contains("s3cret-token"),
                "{format:?} strips by default"
            );
        }
        send(&mut state, super::ImportMsg::ExportIncludeSecretsToggled);
        for format in [
            super::Format::Postman,
            super::Format::Nyawit,
            super::Format::BrunoYaml,
            super::Format::Project,
        ] {
            assert!(
                super::exported(&state, &id, format)
                    .unwrap()
                    .1
                    .contains("s3cret-token"),
                "{format:?} keeps them when asked"
            );
        }
        send(&mut state, super::ImportMsg::OpenExportDialog(id));
        assert!(
            !state.sidebar.export_include_secrets,
            "every export starts with secrets left out"
        );
    }

    #[test]
    fn generated_docs_mask_secrets_even_with_the_export_switch_on() {
        let dir = TempDir::new("generate-docs");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let mut collection = crate::test_support::sample_collection();
        collection.requests[0].auth_type = crate::domain::request::AuthType::Bearer;
        collection.requests[0].bearer_token = "s3cret-token".into();
        crate::app::tree::insert_collection(&mut state, collection);
        let id = state.collections[0].id.clone();
        // An environment secret restored from local app data must not
        // leak into generated docs either.
        state.environments[0]
            .variables
            .insert("apiKey".into(), "env-s3cret".into());
        state.sidebar.export_include_secrets = true;
        // The composition generate_docs saves, without the file picker.
        let imported =
            crate::app::tree::collection_from_state(&state, &state.collections[0].clone());
        let environments: Vec<_> = state
            .scoped_environments(Some(&id))
            .into_iter()
            .cloned()
            .collect();
        let page = nyawit_formats::docs::generate(&[imported], &environments);
        assert!(!page.contains("s3cret-token"), "docs never carry secrets");
        assert!(!page.contains("env-s3cret"), "docs never carry env secrets");
        assert!(page.contains("•••"));
    }

    #[test]
    fn the_sample_request_fills_in_the_url_then_sends() {
        let dir = TempDir::new("start-card");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let sample = crate::app::update::update(
            &mut state,
            crate::message::Message::Import(super::ImportMsg::SampleRequested),
        );
        assert_eq!(sample.units(), 2);
    }

    #[test]
    fn importing_a_postman_custom_method_needs_no_warning() {
        let postman = r#"{"info":{"name":"Dav","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "item":[{"name":"Find","request":{"method":"PROPFIND","url":"https://dav.example/files"}}]}"#;
        let outcome =
            crate::services::import::import_collection(postman).expect("valid Postman file");
        assert!(
            outcome.warnings.is_empty(),
            "PROPFIND imports as a custom method: {:?}",
            outcome.warnings
        );
        let dir = TempDir::new("postman-warnings");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let _ = crate::app::update::update(
            &mut state,
            crate::message::Message::Import(super::ImportMsg::CollectionsImported(outcome)),
        );
        assert!(
            !state
                .status_message
                .as_deref()
                .is_some_and(|m| m.contains("warning")),
            "{:?}",
            state.status_message
        );
    }

    #[test]
    fn a_postman_file_s_variables_arrive_as_an_environment_once() {
        let postman = r#"{"info":{"name":"Shop","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "variable":[{"key":"base","value":"https://shop.example"}],
            "item":[{"name":"List","request":{"method":"GET","url":"{{base}}/items"}}]}"#;
        let dir = TempDir::new("postman-variables");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        for _ in 0..2 {
            let outcome =
                crate::services::import::import_collection(postman).expect("valid Postman file");
            let _ = crate::app::update::update(
                &mut state,
                crate::message::Message::Import(super::ImportMsg::CollectionsImported(outcome)),
            );
        }
        // The only user environment besides the seeded global one.
        let env = state
            .environments
            .iter()
            .find(|e| e.name == "Shop")
            .expect("the imported environment");
        assert!(
            env.is_active,
            "the imported environment is the active one (global stays inactive)"
        );
        assert_eq!(
            env.variables.get("base").map(String::as_str),
            Some("https://shop.example")
        );
        let _ = state.db();
        let reloaded = crate::app::boot::load(dir.path().to_path_buf());
        assert_eq!(
            reloaded.environments.len(),
            2,
            "saved, and not added twice (imported + seeded global)"
        );
        let env = reloaded
            .environments
            .iter()
            .find(|e| e.name == "Shop")
            .unwrap();
        assert!(env.is_active);
    }

    #[test]
    fn an_export_replaces_the_file_whole() {
        let dir = TempDir::new("export");
        let path = dir.path().join("out.json");
        std::fs::write(&path, b"old").unwrap();
        write_atomically(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(!dir.path().join("out.json.tmp").exists());
    }

    #[test]
    fn a_failed_export_leaves_the_target_alone() {
        let dir = TempDir::new("export-fail");
        let target = dir.path().join("taken");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep"), b"data").unwrap();
        assert!(
            write_atomically(&target, b"new").is_err(),
            "a file can't replace a directory"
        );
        assert_eq!(std::fs::read(target.join("keep")).unwrap(), b"data");
        assert!(
            !dir.path().join("taken.tmp").exists(),
            "the temp file is cleaned up"
        );
    }

    #[test]
    fn opening_a_project_folder_closes_the_dialogs_it_came_from() {
        let dir = TempDir::new("project-folder");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        state.import_dialog_open = true;
        state.chrome.open_menu = Some(crate::message::MenuId::SidebarNew);
        let _ = crate::app::update::update(
            &mut state,
            crate::message::Message::Import(super::ImportMsg::ImportCollectionFolder),
        );
        assert!(!state.import_dialog_open);
        assert_eq!(state.chrome.open_menu, None);
    }

    #[test]
    fn a_picked_bru_folder_opens_through_the_migration_dialog() {
        let dir = TempDir::new("project-folder-bru");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let legacy = dir.path().join("legacy");
        std::fs::create_dir_all(legacy.join("environments")).unwrap();
        std::fs::write(
            legacy.join("bruno.json"),
            r#"{"version":"1","name":"Legacy API","type":"collection"}"#,
        )
        .unwrap();
        std::fs::write(
            legacy.join("ping.bru"),
            "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/ping\n}\n",
        )
        .unwrap();

        // Open Collection… with a .bru folder: the migration dialog
        // asks, instead of the import failing on unread .bru files.
        let task = crate::app::update::update(
            &mut state,
            crate::message::Message::Import(super::ImportMsg::ProjectFolderPicked(Some(
                legacy.clone(),
            ))),
        );
        crate::app::settle(&mut state, task);
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(crate::state::workspaces::BruMigrationDialog::Ask { .. })
        ));
        assert!(state.collections.iter().all(|c| c.name != "Legacy API"));

        // Cancelling leaves the folder untouched and does not open it.
        let task = crate::app::update::update(
            &mut state,
            crate::message::Message::Workspace(crate::message::WorkspaceMsg::BruMigrationRefused),
        );
        crate::app::settle(&mut state, task);
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(crate::state::workspaces::BruMigrationDialog::Unsupported { .. })
        ));
        assert!(state.collections.iter().all(|c| c.name != "Legacy API"));
        assert!(legacy.join("ping.bru").is_file());
        assert!(!legacy.join("ping.yml").exists());
        let task = crate::app::update::update(
            &mut state,
            crate::message::Message::Workspace(
                crate::message::WorkspaceMsg::BruMigrationDialogClosed,
            ),
        );
        crate::app::settle(&mut state, task);
        assert!(state.bru_migration_dialog.is_none());
    }

    #[test]
    fn a_markerless_bru_folder_imports_as_a_copy_without_the_dialog() {
        let dir = TempDir::new("project-folder-bru-markerless");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let legacy = dir.path().join("legacy");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(
            legacy.join("ping.bru"),
            "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/ping\n}\n",
        )
        .unwrap();

        // No bruno.json: not a Bruno collection folder to open in
        // place, so Open Collection… imports it as a copy instead of
        // asking about a migration that could never land.
        let task = crate::app::update::update(
            &mut state,
            crate::message::Message::Import(super::ImportMsg::ProjectFolderPicked(Some(
                legacy.clone(),
            ))),
        );
        crate::app::settle(&mut state, task);
        assert!(state.bru_migration_dialog.is_none());
        assert!(
            state
                .collections
                .iter()
                .any(|c| c.name == "Imported from Bruno"),
            "{:?}",
            state
                .collections
                .iter()
                .map(|c| &c.name)
                .collect::<Vec<_>>()
        );
        assert!(legacy.join("ping.bru").is_file());
        assert!(!legacy.join("ping.yml").exists());
        assert!(!legacy.join("opencollection.yml").exists());
    }

    #[test]
    fn a_single_bru_file_is_pickable_and_imports_as_a_copy() {
        assert!(super::COLLECTION_FILE_EXTENSIONS.contains(&"bru"));
        let dir = TempDir::new("import-single-bru");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let outcome = crate::services::import::import_collection(
            "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/ping\n}\n",
        )
        .expect("a single .bru request imports");
        let task = crate::app::update::update(
            &mut state,
            crate::message::Message::Import(super::ImportMsg::CollectionsImported(outcome)),
        );
        crate::app::settle(&mut state, task);
        assert!(state.bru_migration_dialog.is_none());
        assert!(
            state.requests.values().flatten().any(|r| r.name == "Ping"),
            "the .bru request landed in the workspace"
        );
    }

    #[test]
    fn replacing_a_bru_collection_by_import_asks_before_migrating() {
        let dir = TempDir::new("import-replace-bru");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let legacy = dir.path().join("legacy");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(
            legacy.join("bruno.json"),
            r#"{"version":"1","name":"Legacy API","type":"collection"}"#,
        )
        .unwrap();
        std::fs::write(
            legacy.join("ping.bru"),
            "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/ping\n}\n",
        )
        .unwrap();
        let send = |state: &mut crate::app::AppState, msg: crate::message::Message| {
            let task = crate::app::update::update(state, msg);
            crate::app::settle(state, task);
        };
        send(
            &mut state,
            crate::message::Message::Workspace(
                crate::message::WorkspaceMsg::CollectionFolderPicked(Some(legacy.clone())),
            ),
        );
        send(
            &mut state,
            crate::message::Message::Workspace(crate::message::WorkspaceMsg::BruMigrationAgreed),
        );
        assert!(state.collections.iter().any(|c| c.name == "Legacy API"));

        // Import a same-named collection and choose Replace: the
        // folder is now YAML, so replacing it writes YAML directly.
        let outcome = crate::services::import::import_collection(
            r#"{"info":{"name":"Legacy API","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},"item":[{"name":"Pong","request":{"method":"GET","url":"https://x.io/pong"}}]}"#,
        )
        .expect("postman import");
        send(
            &mut state,
            crate::message::Message::Import(super::ImportMsg::CollectionsImported(outcome)),
        );
        assert!(state.sidebar.import_clash.is_some(), "clash asks first");
        send(
            &mut state,
            crate::message::Message::Import(super::ImportMsg::ClashResolved(
                crate::message::ClashChoice::Replace,
            )),
        );
        assert!(matches!(
            state.bru_migration_dialog,
            Some(crate::state::workspaces::BruMigrationDialog::Report { .. })
        ));
        assert!(legacy.join("opencollection.yml").is_file());
        assert!(!legacy.join("ping.bru").exists());
    }

    #[test]
    fn a_project_walk_keeps_only_bounded_text_files() {
        let dir = TempDir::new("project-walk");
        let root = dir.path();
        let write = |relative: &str, content: &[u8]| {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, content).unwrap();
        };
        write("nyawit.collection.json", b"{}");
        write("requests/a.nyawit.json", b"{}");
        write("requests/b.yml", b"y: 1");
        write("environments/local.YML", b"x: y");
        write("environments/dev.toml", b"k=1");
        write("auth/login.bru", b"x");
        // Never descended into, whatever they hold.
        write(".git/ignored.json", b"{}");
        write("node_modules/pkg.json", b"{}");
        write("target/build.json", b"{}");
        // Wrong extension, no extension, past the byte cap, not UTF-8.
        write("README.md", b"# hi");
        write("notes", b"hi");
        write("big.json", b"12345");
        write("bad.json", &[0xff, 0xfe]);

        let files = super::collect_project_files(root, 2000, 4).expect("folder reads");
        let paths: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "nyawit.collection.json",
                "auth/login.bru",
                "environments/dev.toml",
                "environments/local.YML",
                "requests/a.nyawit.json",
                "requests/b.yml",
            ],
            "sorted walk, `/` separators, only project text files: {paths:?}"
        );
        // The file cap truncates the same sorted walk.
        let capped = super::collect_project_files(root, 2, 4).expect("folder reads");
        assert_eq!(capped.len(), 2);
    }

    #[test]
    fn project_file_and_dir_names_are_judged_case_insensitively() {
        use std::path::Path;

        assert!(super::is_project_file(Path::new("A.JSON")));
        assert!(super::is_project_file(Path::new("a.nyawit.json")));
        assert!(!super::is_project_file(Path::new("README.md")));
        assert!(!super::is_project_file(Path::new("no-extension")));
        assert!(super::is_skipped_project_dir(".GIT"));
        assert!(super::is_skipped_project_dir("Target"));
        assert!(!super::is_skipped_project_dir("requests"));
    }

    #[test]
    fn a_project_tree_overwrites_matching_files_and_leaves_the_rest() {
        let dir = TempDir::new("project-write");
        let root = dir.path();
        std::fs::create_dir_all(root.join("requests")).unwrap();
        std::fs::write(root.join("requests/a.json"), b"old").unwrap();
        std::fs::write(root.join("keep.txt"), b"keep").unwrap();

        let written = write_tree(
            root,
            &[
                ("requests/a.json".to_owned(), "new".to_owned()),
                ("environments/e.yml".to_owned(), "x: y".to_owned()),
            ],
        )
        .unwrap();
        assert_eq!(written, 2);
        assert_eq!(std::fs::read(root.join("requests/a.json")).unwrap(), b"new");
        assert_eq!(
            std::fs::read(root.join("environments/e.yml")).unwrap(),
            b"x: y",
            "parent directories are created"
        );
        assert_eq!(std::fs::read(root.join("keep.txt")).unwrap(), b"keep");

        assert!(
            write_tree(root, &[("../evil.json".to_owned(), "x".to_owned())]).is_err(),
            "a path escaping the picked folder is refused"
        );
        assert!(!root.parent().unwrap().join("evil.json").exists());
    }

    #[test]
    fn an_export_carries_only_its_own_collections_environments() {
        let dir = TempDir::new("export-scoped-envs");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let collection = crate::test_support::sample_collection();
        crate::app::tree::insert_collection(&mut state, collection);
        let id = state.collections[0].id.clone();
        let env = |id: &str, name: &str, value: &str| crate::domain::environment::AppEnvironment {
            id: id.into(),
            name: name.into(),
            variables: [("apiKey".to_owned(), value.to_owned())].into(),
            is_active: false,
            var_meta: Default::default(),
            extends: None,
        };
        // Another collection's folder environment, secrets and all,
        // plus a workspace-global one that may ride along.
        state
            .environments
            .push(env("other-env", "Other", "other-secret-value"));
        state
            .folder_environments
            .insert("other-env".into(), dir.path().join("other-collection"));
        state
            .environments
            .push(env("global-env", "Globalish", "global-value"));
        state.sidebar.export_include_secrets = true;
        for format in [
            super::Format::Postman,
            super::Format::BrunoYaml,
            super::Format::Project,
        ] {
            let text = super::exported(&state, &id, format).unwrap().1;
            assert!(
                !text.contains("other-secret-value"),
                "{format:?} must not carry another collection's environment"
            );
            assert!(
                text.contains("global-value"),
                "{format:?} still carries the workspace global"
            );
        }
    }
}
