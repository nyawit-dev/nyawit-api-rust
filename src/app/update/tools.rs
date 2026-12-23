//! The developer-tools dialog's updates. Every output is recomputed
//! from the inputs on each edit, so what is shown is always current.

use iced::Task;

use nyawit_core::tools::{self, Base64Variant};

use crate::app::AppState;
use crate::message::{Message, RequestMsg, ToolsMsg};
use crate::state::tools::{Base64Mode, ToolsDialog, ToolsTab};

pub(super) fn handle(state: &mut AppState, msg: ToolsMsg) -> Task<Message> {
    match msg {
        ToolsMsg::Opened { tab, collection_id } => {
            state.palette_open = false;
            state.sidebar.context_menu = None;
            state.chrome.open_menu = None;
            let mut dialog = ToolsDialog::new(tab);
            // The JWT tab starts from the active tab's bearer token when
            // it has one — the token people usually want to inspect.
            let bearer = state.tabs.active_tab().bearer_token.clone();
            if !bearer.trim().is_empty() {
                dialog.jwt_input = bearer;
            }
            dialog.openapi_collection = collection_id
                .filter(|id| state.collections.iter().any(|c| &c.id == id))
                .or_else(|| state.collections.first().map(|c| c.id.clone()));
            dialog.uuid_generated = vec![tools::new_uuid()];
            dialog.timestamp_input = (nyawit_core::time::now_millis() / 1_000).to_string();
            state.tools_dialog = Some(dialog);
            refresh_jwt(state);
            refresh_timestamp(state);
            refresh_openapi(state);
            Task::none()
        }
        ToolsMsg::Closed => {
            state.tools_dialog = None;
            Task::none()
        }
        ToolsMsg::TabSelected(tab) => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.tab = tab;
            }
            if tab == ToolsTab::OpenApi {
                refresh_openapi(state);
            }
            Task::none()
        }
        ToolsMsg::JwtInputChanged(input) => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.jwt_input = input;
            }
            refresh_jwt(state);
            Task::none()
        }
        ToolsMsg::JwtSecretChanged(secret) => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.jwt_secret = secret;
            }
            refresh_jwt(state);
            Task::none()
        }
        ToolsMsg::Base64InputChanged(input) => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.base64_input = input;
            }
            refresh_base64(state);
            Task::none()
        }
        ToolsMsg::Base64ModeChanged(mode) => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.base64_mode = mode;
            }
            refresh_base64(state);
            Task::none()
        }
        ToolsMsg::Base64UrlSafeToggled(url_safe) => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.base64_url_safe = url_safe;
            }
            refresh_base64(state);
            Task::none()
        }
        ToolsMsg::Base64Swapped => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.base64_input = std::mem::take(&mut dialog.base64_output);
                dialog.base64_mode = match dialog.base64_mode {
                    Base64Mode::Encode => Base64Mode::Decode,
                    Base64Mode::Decode => Base64Mode::Encode,
                };
            }
            refresh_base64(state);
            Task::none()
        }
        ToolsMsg::TimestampInputChanged(input) => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.timestamp_input = input;
            }
            refresh_timestamp(state);
            Task::none()
        }
        ToolsMsg::TimestampNow => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.timestamp_input = (nyawit_core::time::now_millis() / 1_000).to_string();
            }
            refresh_timestamp(state);
            Task::none()
        }
        ToolsMsg::UuidGenerate => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.uuid_generated.insert(0, tools::new_uuid());
                dialog.uuid_generated.truncate(8);
            }
            Task::none()
        }
        ToolsMsg::UuidInputChanged(input) => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.uuid_output = if input.trim().is_empty() {
                    String::new()
                } else {
                    tools::describe_uuid(&input).unwrap_or_else(|e| e)
                };
                dialog.uuid_input = input;
            }
            Task::none()
        }
        ToolsMsg::Copy(text) => {
            state.status_message = Some("Copied to clipboard".to_owned());
            iced::clipboard::write::<Message>(text)
        }
        ToolsMsg::OpenApiCollectionSelected(id) => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.openapi_collection = Some(id);
            }
            refresh_openapi(state);
            Task::none()
        }
        ToolsMsg::OpenApiFormatChanged(json) => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.openapi_json = json;
            }
            refresh_openapi(state);
            Task::none()
        }
        ToolsMsg::OpenApiSecretsToggled(include) => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.openapi_include_secrets = include;
            }
            refresh_openapi(state);
            Task::none()
        }
        ToolsMsg::OpenApiSave => save_openapi(state),
        ToolsMsg::OpenApiSaved(result) => {
            state.status_message = Some(match result {
                Ok(path) => format!("OpenAPI spec saved to {path}"),
                Err(e) => format!("Couldn't save the OpenAPI spec: {e}"),
            });
            Task::none()
        }
        ToolsMsg::GqlSearchChanged(search) => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.gql_search = search;
            }
            Task::none()
        }
        ToolsMsg::GqlTypeSelected(name) => {
            if let Some(dialog) = &mut state.tools_dialog {
                dialog.gql_selected_type = Some(name);
                dialog.gql_snippet.clear();
            }
            Task::none()
        }
        ToolsMsg::GqlPasteFromClipboard => {
            iced::clipboard::read().map(|text| Message::Tools(ToolsMsg::GqlClipboardRead(text)))
        }
        ToolsMsg::GqlClipboardRead(text) => {
            if let Some(dialog) = &mut state.tools_dialog {
                let text = text.unwrap_or_default();
                match serde_json::from_str::<serde_json::Value>(&text)
                    .map_err(|e| format!("Not JSON: {e}"))
                    .and_then(|json| {
                        nyawit_core::domain::graphql_schema::parse_introspection(&json)
                    }) {
                    Ok(schema) => {
                        dialog.gql_selected_type = schema.query_type.clone();
                        dialog.gql_schema = Some(schema);
                        dialog.gql_error = None;
                    }
                    Err(e) => dialog.gql_error = Some(e),
                }
            }
            Task::none()
        }
        ToolsMsg::GqlFetchFromTab => {
            // The fetch itself is the request tab's existing flow; the
            // explorer reads the schema off the tab when it lands.
            super::request::handle(state, RequestMsg::GraphQLFetchSchema)
        }
        ToolsMsg::GqlFieldSelected(field) => {
            let schema = effective_schema(state);
            if let (Some(dialog), Some(schema)) = (&mut state.tools_dialog, schema)
                && let Some(type_name) = dialog.gql_selected_type.clone()
            {
                dialog.gql_snippet = schema.field_snippet(&type_name, &field).unwrap_or_default();
            }
            Task::none()
        }
        ToolsMsg::GqlInsertSnippet => {
            let snippet = state
                .tools_dialog
                .as_ref()
                .map(|d| d.gql_snippet.clone())
                .unwrap_or_default();
            if snippet.is_empty() {
                return Task::none();
            }
            state.tools_dialog = None;
            let tab = state.tabs.active_tab_mut();
            let current = tab.body_editor.content();
            let query = if current.trim().is_empty() {
                format!("{{\n  {}\n}}", snippet.replace('\n', "\n  "))
            } else if let Some(close) = current.rfind('}') {
                format!(
                    "{}\n  {}\n{}",
                    current[..close].trim_end(),
                    snippet.replace('\n', "\n  "),
                    &current[close..]
                )
            } else {
                format!("{current}\n{snippet}")
            };
            tab.replace_body_text(query)
                .map(|m| Message::Request(RequestMsg::BodyEdited(m)))
        }
    }
}

/// The schema the explorer shows: the pasted one, else the active
/// tab's fetched one.
pub(crate) fn effective_schema(
    state: &AppState,
) -> Option<nyawit_core::domain::graphql_schema::GqlSchema> {
    state
        .tools_dialog
        .as_ref()
        .and_then(|d| d.gql_schema.clone())
        .or_else(|| state.tabs.active_tab().gql_schema.clone())
}

fn refresh_jwt(state: &mut AppState) {
    let Some(dialog) = &mut state.tools_dialog else {
        return;
    };
    if dialog.jwt_input.trim().is_empty() {
        dialog.jwt_output.clear();
        dialog.jwt_error = None;
        return;
    }
    match tools::decode_jwt(&dialog.jwt_input) {
        Ok(decoded) => {
            let now = nyawit_core::time::now_millis() / 1_000;
            let mut out = format!(
                "Algorithm: {}\n{}\n\nHeader\n{}\n\nPayload\n{}",
                decoded.algorithm,
                tools::jwt_time_state(&decoded, now),
                decoded.header,
                decoded.payload
            );
            for (label, claim) in [
                ("Issued at", decoded.issued_at),
                ("Not before", decoded.not_before),
                ("Expires at", decoded.expires_at),
            ] {
                if let Some(secs) = claim {
                    out.push_str(&format!(
                        "\n{label}: {} ({secs})",
                        tools::format_utc(secs * 1_000)
                    ));
                }
            }
            if !dialog.jwt_secret.is_empty() {
                out.push_str(
                    &match tools::verify_jwt_hmac(&dialog.jwt_input, &dialog.jwt_secret) {
                        Ok(true) => "\n\nSignature: verified ✓".to_owned(),
                        Ok(false) => "\n\nSignature: does not match this secret ✗".to_owned(),
                        Err(e) => format!("\n\nSignature: {e}"),
                    },
                );
            }
            dialog.jwt_output = out;
            dialog.jwt_error = None;
        }
        Err(e) => {
            dialog.jwt_output.clear();
            dialog.jwt_error = Some(e);
        }
    }
}

fn refresh_base64(state: &mut AppState) {
    let Some(dialog) = &mut state.tools_dialog else {
        return;
    };
    let result = match dialog.base64_mode {
        Base64Mode::Encode => Ok(tools::base64_encode(
            &dialog.base64_input,
            if dialog.base64_url_safe {
                Base64Variant::UrlSafe
            } else {
                Base64Variant::Standard
            },
        )),
        Base64Mode::Decode => tools::base64_decode(&dialog.base64_input),
    };
    match result {
        Ok(output) => {
            dialog.base64_output = output;
            dialog.base64_error = None;
        }
        Err(e) => {
            dialog.base64_output.clear();
            dialog.base64_error = Some(e);
        }
    }
}

fn refresh_timestamp(state: &mut AppState) {
    let Some(dialog) = &mut state.tools_dialog else {
        return;
    };
    let input = dialog.timestamp_input.trim().to_owned();
    if input.is_empty() {
        dialog.timestamp_output.clear();
        dialog.timestamp_error = None;
        return;
    }
    let parsed = tools::parse_timestamp(&input)
        .map(|ts| (ts.millis, format!("Read as {}", ts.unit)))
        .or_else(|_| {
            tools::parse_datetime_utc(&input).map(|millis| (millis, "Read as a UTC date".into()))
        });
    match parsed {
        Ok((millis, note)) => {
            let now = nyawit_core::time::now_millis();
            let relative = if millis <= now {
                format!("{} ago", tools::human_duration((now - millis) / 1_000))
            } else {
                format!("in {}", tools::human_duration((millis - now) / 1_000))
            };
            dialog.timestamp_output = format!(
                "{note}\nUTC: {}\nRFC 3339: {}\nSeconds: {}\nMilliseconds: {}\nRelative: {relative}",
                tools::format_utc(millis),
                tools::format_rfc3339(millis),
                millis / 1_000,
                millis,
            );
            dialog.timestamp_error = None;
        }
        Err(e) => {
            dialog.timestamp_output.clear();
            dialog.timestamp_error =
                Some(format!("{e} — or a date like 2026-12-23 07:42:57 (UTC)"));
        }
    }
}

fn refresh_openapi(state: &mut AppState) {
    let Some(dialog) = &state.tools_dialog else {
        return;
    };
    let Some(collection_id) = dialog.openapi_collection.clone() else {
        if let Some(dialog) = &mut state.tools_dialog {
            dialog.openapi_preview.clear();
            dialog.openapi_summary = "No collection to generate from yet".to_owned();
        }
        return;
    };
    crate::app::lazy::ensure_collection(state, &collection_id);
    let Some(collection) = state
        .collections
        .iter()
        .find(|c| c.id == collection_id)
        .cloned()
    else {
        return;
    };
    let imported = crate::app::tree::collection_from_state(state, &collection);
    let dialog = state.tools_dialog.as_ref().expect("checked above");
    let options = crate::services::import::ExportOptions {
        include_secrets: dialog.openapi_include_secrets,
    };
    let (paths, operations) = nyawit_formats::import::openapi_export::summary(&imported, options);
    let preview = if dialog.openapi_json {
        crate::services::import::openapi_export(&imported, options)
    } else {
        crate::services::import::openapi_export_yaml(&imported, options)
    };
    let dialog = state.tools_dialog.as_mut().expect("checked above");
    dialog.openapi_summary = format!(
        "{} · {paths} path{} · {operations} operation{}",
        collection.name,
        if paths == 1 { "" } else { "s" },
        if operations == 1 { "" } else { "s" },
    );
    dialog.openapi_preview = preview;
}

fn save_openapi(state: &mut AppState) -> Task<Message> {
    let Some(dialog) = &state.tools_dialog else {
        return Task::none();
    };
    if dialog.openapi_preview.is_empty() {
        return Task::none();
    }
    let name = dialog
        .openapi_collection
        .as_ref()
        .and_then(|id| state.collections.iter().find(|c| &c.id == id))
        .map_or_else(|| "collection".to_owned(), |c| c.name.clone());
    let (file_name, filter, extensions): (String, &str, &[&str]) = if dialog.openapi_json {
        (format!("{name}.openapi.json"), "JSON", &["json"])
    } else {
        (format!("{name}.openapi.yml"), "YAML", &["yml", "yaml"])
    };
    let text = dialog.openapi_preview.clone();
    Task::perform(
        async move {
            let file = rfd::AsyncFileDialog::new()
                .set_file_name(&file_name)
                .add_filter(filter, extensions)
                .set_title("Save OpenAPI Specification")
                .save_file()
                .await?;
            let path = file.path().to_path_buf();
            Some(
                std::fs::write(&path, text)
                    .map(|()| path.display().to_string())
                    .map_err(|e| format!("{}: {e}", path.display())),
            )
        },
        |outcome| match outcome {
            Some(result) => Message::Tools(ToolsMsg::OpenApiSaved(result)),
            None => Message::App(crate::message::AppMsg::Noop),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::scratch_state;
    use crate::test_support::TempDir;

    fn open(dir: &TempDir, tab: ToolsTab) -> AppState {
        let mut state = scratch_state(dir.path().to_path_buf());
        let _ = handle(
            &mut state,
            ToolsMsg::Opened {
                tab,
                collection_id: None,
            },
        );
        state
    }

    #[test]
    fn jwt_tab_decodes_and_verifies() {
        let dir = TempDir::new("tools-jwt");
        let mut state = open(&dir, ToolsTab::Jwt);
        let token = nyawit_core::jwt::make_jwt_at("user-42", "secret", 1_700_000_000);
        let _ = handle(&mut state, ToolsMsg::JwtInputChanged(token));
        let _ = handle(&mut state, ToolsMsg::JwtSecretChanged("secret".to_owned()));
        let dialog = state.tools_dialog.as_ref().unwrap();
        assert!(
            dialog.jwt_output.contains("user-42"),
            "{}",
            dialog.jwt_output
        );
        assert!(
            dialog.jwt_output.contains("verified"),
            "{}",
            dialog.jwt_output
        );
    }

    #[test]
    fn base64_and_timestamp_tabs_convert() {
        let dir = TempDir::new("tools-convert");
        let mut state = open(&dir, ToolsTab::Base64);
        let _ = handle(&mut state, ToolsMsg::Base64InputChanged("hello".to_owned()));
        assert_eq!(
            state.tools_dialog.as_ref().unwrap().base64_output,
            "aGVsbG8="
        );
        let _ = handle(&mut state, ToolsMsg::Base64Swapped);
        assert_eq!(state.tools_dialog.as_ref().unwrap().base64_output, "hello");

        let _ = handle(
            &mut state,
            ToolsMsg::TimestampInputChanged("1700000000".to_owned()),
        );
        let dialog = state.tools_dialog.as_ref().unwrap();
        assert!(
            dialog.timestamp_output.contains("2023-11-14 22:13:20 UTC"),
            "{}",
            dialog.timestamp_output
        );
    }

    /// Renders every tools tab headlessly to PNGs in
    /// `NYAWIT_TOOLS_SHOTS` (default `/var/tmp/tools-shots`), seeded
    /// with a sample token, collection and GraphQL schema — the
    /// screenshot evidence for this dialog.
    #[test]
    #[ignore = "screenshot: renders the tools dialog tabs to PNG files"]
    fn tools_dialog_screenshots() {
        use iced::advanced::graphics::text::font_system;
        use iced::advanced::renderer::{Headless, Style};
        use iced::{Color, Pixels, Size, mouse};
        use iced_runtime::user_interface::UserInterface;

        let dir = std::env::var_os("NYAWIT_TOOLS_SHOTS").map_or_else(
            || std::path::PathBuf::from("/var/tmp/tools-shots"),
            Into::into,
        );
        std::fs::create_dir_all(&dir).unwrap();
        {
            let mut fonts = font_system().write().unwrap();
            for bytes in [
                include_bytes!("../../../assets/fonts/lucide.ttf").as_slice(),
                include_bytes!("../../../assets/fonts/JetBrainsMono-Regular.ttf").as_slice(),
                include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf").as_slice(),
                include_bytes!("../../../assets/fonts/NotoSans-Medium.ttf").as_slice(),
            ] {
                fonts.load_font(std::borrow::Cow::Borrowed(bytes));
            }
        }
        let mut renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::ui::theme::UI_FONT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");

        let scratch = TempDir::new("tools-shots");
        let mut state = open(&scratch, ToolsTab::Jwt);
        // Seed a collection with requests for the OpenAPI tab.
        let collection = crate::domain::collection::Collection::new("Toko Sawit API".into());
        let collection_id = collection.id.clone();
        state.collections.push(collection);
        let mut requests = Vec::new();
        for (name, method, url) in [
            (
                "List products",
                "GET",
                "https://api.example.com/v1/products?limit=10",
            ),
            (
                "Create product",
                "POST",
                "https://api.example.com/v1/products",
            ),
            (
                "Get product",
                "GET",
                "https://api.example.com/v1/products/{{id}}",
            ),
        ] {
            let mut request =
                crate::domain::collection::SavedRequest::new_in(collection_id.clone(), name.into());
            request.method = method
                .parse()
                .unwrap_or(crate::domain::request::HttpMethod::Get);
            request.url = url.into();
            requests.push(request);
        }
        state.requests.insert(collection_id.clone(), requests);
        // Seed inputs.
        let token = nyawit_core::jwt::make_jwt_at("user-42", "secret", 1_700_000_000);
        let _ = handle(&mut state, ToolsMsg::JwtInputChanged(token));
        let _ = handle(&mut state, ToolsMsg::JwtSecretChanged("secret".into()));
        let _ = handle(
            &mut state,
            ToolsMsg::Base64InputChanged("halo, dunia".into()),
        );
        let _ = handle(
            &mut state,
            ToolsMsg::OpenApiCollectionSelected(collection_id),
        );
        let schema = nyawit_core::domain::graphql_schema::parse_introspection(
            &serde_json::json!({"data": {"__schema": {
                "queryType": {"name": "Query"},
                "mutationType": {"name": "Mutation"},
                "subscriptionType": null,
                "types": [
                    {"name": "Query", "kind": "OBJECT", "description": "Root query",
                     "fields": [
                        {"name": "me", "description": "The signed-in user",
                         "type": {"kind": "OBJECT", "name": "User", "ofType": null}, "args": []},
                        {"name": "products", "description": null,
                         "type": {"kind": "LIST", "name": null, "ofType":
                            {"kind": "OBJECT", "name": "Product", "ofType": null}},
                         "args": [{"name": "limit", "description": null,
                            "type": {"kind": "SCALAR", "name": "Int", "ofType": null}}]}
                     ], "inputFields": null, "enumValues": null},
                    {"name": "User", "kind": "OBJECT", "description": null,
                     "fields": [
                        {"name": "id", "description": null,
                         "type": {"kind": "NON_NULL", "name": null, "ofType":
                            {"kind": "SCALAR", "name": "ID", "ofType": null}}, "args": []},
                        {"name": "name", "description": null,
                         "type": {"kind": "SCALAR", "name": "String", "ofType": null}, "args": []}
                     ], "inputFields": null, "enumValues": null},
                    {"name": "Product", "kind": "OBJECT", "description": null,
                     "fields": [
                        {"name": "id", "description": null,
                         "type": {"kind": "SCALAR", "name": "ID", "ofType": null}, "args": []},
                        {"name": "price", "description": null,
                         "type": {"kind": "SCALAR", "name": "Float", "ofType": null}, "args": []}
                     ], "inputFields": null, "enumValues": null}
                ]
            }}}),
        )
        .unwrap();
        state.tabs.active_tab_mut().gql_schema = Some(schema);
        let _ = handle(&mut state, ToolsMsg::GqlTypeSelected("Query".into()));
        let _ = handle(&mut state, ToolsMsg::GqlFieldSelected("me".into()));

        let mut cache = None;
        for tab in ToolsTab::ALL {
            let _ = handle(&mut state, ToolsMsg::TabSelected(tab));
            for _ in 0..2 {
                let theme = crate::ui::theme::Palette::iced_theme();
                let style = Style {
                    text_color: state.tokens().text,
                };
                let mut ui = UserInterface::build(
                    crate::ui::layout::view(&state),
                    Size::new(1280.0, 800.0),
                    cache.take().unwrap_or_default(),
                    &mut renderer,
                );
                ui.draw(&mut renderer, &theme, &style, mouse::Cursor::Unavailable);
                cache = Some(ui.into_cache());
            }
            let pixels = renderer.screenshot(Size::new(1280, 800), 1.0, Color::BLACK);
            assert_eq!(pixels.len(), 1280 * 800 * 4, "empty frame for {tab:?}");
            let path = dir.join(format!("tools-{}.png", tab.label().to_lowercase()));
            image::save_buffer(&path, &pixels, 1280, 800, image::ColorType::Rgba8).unwrap();
            eprintln!("SHOT {}", path.display());
        }
    }

    #[test]
    fn openapi_tab_generates_a_preview() {
        let dir = TempDir::new("tools-openapi");
        let state = open(&dir, ToolsTab::OpenApi);
        // No collections in a scratch workspace: the tab says so.
        let dialog = state.tools_dialog.as_ref().unwrap();
        assert!(dialog.openapi_summary.contains("No collection"));
    }
}
