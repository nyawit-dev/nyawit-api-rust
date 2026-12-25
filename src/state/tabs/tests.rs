use super::*;

#[cfg(test)]
mod body_syntax_tests {
    use super::*;

    #[test]
    fn declared_json_always_wins() {
        assert_eq!(
            body_syntax_for(BodyType::Raw(RawBodyType::Json), ""),
            "json"
        );
        assert_eq!(
            body_syntax_for(BodyType::Raw(RawBodyType::Json), "not json at all"),
            "json"
        );
    }

    /// The reported bug: JSON pasted into a body whose declared type is not JSON
    /// must still be highlighted as JSON.
    #[test]
    fn json_content_is_detected_regardless_of_declared_type() {
        for body_type in [BodyType::None, BodyType::Raw(RawBodyType::Text)] {
            assert_eq!(
                body_syntax_for(body_type, r#"{"name": "value"}"#),
                "json",
                "object body should highlight as json"
            );
            assert_eq!(
                body_syntax_for(body_type, "[1, 2, 3]"),
                "json",
                "array body should highlight as json"
            );
            assert_eq!(
                body_syntax_for(body_type, "  \n {\"a\": 1} \n "),
                "json",
                "surrounding whitespace must not defeat detection"
            );
        }
    }

    #[test]
    fn plain_text_stays_plain() {
        assert_eq!(
            body_syntax_for(BodyType::Raw(RawBodyType::Text), "hello world"),
            "txt"
        );
        assert_eq!(body_syntax_for(BodyType::None, ""), "txt");
        assert_eq!(
            body_syntax_for(BodyType::Raw(RawBodyType::Text), "key=value&x=1"),
            "txt"
        );
    }

    /// A GraphQL query is brace-delimited exactly like JSON, so the structural
    /// sniff must not claim it — the whole query would render as broken JSON.
    #[test]
    fn graphql_queries_are_not_sniffed_as_json() {
        assert_eq!(body_syntax(BodyType::GraphQL), "txt");
        assert_eq!(body_syntax_for(BodyType::GraphQL, "{ me { id } }"), "txt");
        assert_eq!(
            body_syntax_for(BodyType::GraphQL, r#"{"query":"{ me }"}"#),
            "txt"
        );
    }

    /// Detection is structural, not a parse: a half-typed body is still JSON as
    /// far as highlighting is concerned, which is the common case while editing.
    #[test]
    fn incomplete_json_is_still_treated_as_json() {
        assert!(has_json_shape("{\"a\": }"));
        assert!(has_json_shape("{,,}"));
        // But an unclosed body genuinely has no closing bracket yet.
        assert!(!has_json_shape("{\"a\": 1"));
    }

    /// Replacing the body (Format, curl import, scripts) must re-language the
    /// editor, since that path keeps the existing editor for undo history.
    #[test]
    fn replacing_body_text_updates_the_editor_syntax() {
        let mut tab = RequestTabState::new();
        tab.body_type = BodyType::Raw(RawBodyType::Text);
        tab.reset_body_editor("plain text here");
        assert_eq!(tab.body_editor.syntax(), "txt");

        let _ = tab.replace_body_text(r#"{"now": "json"}"#.to_owned());

        assert_eq!(
            tab.body_editor.syntax(),
            "json",
            "a JSON replacement should switch the editor to json"
        );
    }
}

#[cfg(test)]
mod viewer_page_tests {
    use super::*;

    fn pages_of(text: &str) -> Vec<String> {
        let starts = page_starts(text);
        starts
            .iter()
            .enumerate()
            .map(|(i, &s)| {
                let e = starts.get(i + 1).copied().unwrap_or(text.len());
                text[s..e].to_owned()
            })
            .collect()
    }

    #[test]
    fn small_bodies_are_a_single_page() {
        assert_eq!(page_starts("{\"a\": 1}"), vec![0]);
    }

    #[test]
    fn pages_tile_contiguously_without_gaps() {
        let text = "x".repeat(VIEWER_PAGE_BYTES * 3 + 123);
        let pages = pages_of(&text);
        assert!(
            pages.len() >= 3,
            "expected several pages, got {}",
            pages.len()
        );
        assert_eq!(
            pages.concat(),
            text,
            "pages must cover the body exactly once"
        );
        assert!(pages.iter().all(|p| p.len() <= VIEWER_PAGE_BYTES));
    }

    /// Cutting at a byte offset inside a multi-byte character would panic, and
    /// `panic = "abort"` makes that fatal.
    #[test]
    fn paging_never_splits_a_character() {
        // 3 bytes each, so page boundaries land mid-character.
        let text = "€".repeat(VIEWER_PAGE_BYTES + 10);
        let pages = pages_of(&text);
        assert!(pages.len() > 1);
        assert_eq!(pages.concat(), text);
        assert!(pages.iter().all(|p| p.chars().all(|c| c == '€')));
    }

    /// A body can be modest in bytes yet have a pathological line count, which
    /// costs layout time per line regardless of total size.
    #[test]
    fn line_count_is_capped_per_page() {
        let text = "\n".repeat(VIEWER_PAGE_LINES * 3);
        assert!(
            text.len() < VIEWER_PAGE_BYTES,
            "stays under the byte budget"
        );
        let pages = pages_of(&text);
        assert!(pages.len() > 1, "line flood must still page");
        assert_eq!(pages.concat(), text, "no lines may be skipped");
        assert!(
            pages
                .iter()
                .all(|p| p.lines().count() <= VIEWER_PAGE_LINES + 1)
        );
    }

    #[test]
    fn tab_memory_budget_evicts_inactive_responses_only() {
        let mut manager = TabManager::default();
        for _ in 0..2 {
            manager.new_tab();
        }
        for tab in &mut manager.tabs {
            tab.response = Some(HttpResponse {
                body: "x".repeat(10_000),
                body_size: 10_000,
                ..Default::default()
            });
            tab.set_viewer_content("y".repeat(10_000), false);
        }
        manager.active = 2;
        let evicted = manager.enforce_memory_budget(25_000);
        assert_eq!(evicted, 2, "both inactive holders evicted to fit");
        assert_eq!(
            manager.tabs[2].viewer_full.len(),
            10_000,
            "active tab untouched"
        );
        for tab in &manager.tabs[..2] {
            assert!(
                tab.viewer_full.contains("memory budget"),
                "eviction is explained"
            );
            assert_eq!(tab.response_truncated_bytes, Some(10_000));
            assert!(tab.response.as_ref().unwrap().body.is_empty());
        }
        assert_eq!(
            manager.enforce_memory_budget(25_000),
            0,
            "already within budget"
        );
    }

    #[test]
    fn set_viewer_content_pages_and_navigates() {
        let mut tab = RequestTabState::new();

        tab.set_viewer_content("small".to_owned(), false);
        assert_eq!(tab.response_truncated_bytes, None);
        assert_eq!(tab.viewer_page_count(), 1);
        assert_eq!(tab.response_editor.content(), "small");

        let huge = "y".repeat(VIEWER_PAGE_BYTES + 1_000);
        tab.set_viewer_content(huge.clone(), false);
        assert_eq!(tab.viewer_page_count(), 2);
        assert_eq!(tab.response_truncated_bytes, Some(huge.len()));
        // The editor must hold only the current page, not the whole body.
        assert!(tab.response_editor.content().len() <= VIEWER_PAGE_BYTES);

        tab.show_viewer_page(1);
        assert_eq!(tab.viewer_page, 1);
        assert_eq!(
            tab.response_editor.content(),
            &huge[tab.viewer_page_span().0..]
        );

        // Out-of-range pages clamp instead of panicking.
        tab.show_viewer_page(99);
        assert_eq!(tab.viewer_page, 1);
    }

    #[test]
    fn form_expand_toggles_and_pages() {
        use crate::domain::request::{FormField, FormFieldType};

        let value = "v".repeat(VIEWER_PAGE_BYTES + 10);
        let mut tab = RequestTabState::new();
        tab.form_fields.push(FormField {
            id: "f1".to_owned(),
            key: "doc".to_owned(),
            value: value.clone(),
            field_type: FormFieldType::Text,
            enabled: true,
            file_name: None,
            file_data: None,
            file_path: None,
            file_size: None,
            mime_type: None,
        });

        assert!(!tab.form_viewers.contains_key("f1"));
        tab.toggle_form_expand("f1");
        {
            let viewer = tab.form_viewers.get("f1").expect("expanded");
            assert_eq!(viewer.page(), 0);
            assert_eq!(viewer.page_count(), 2);
            let (start, end) = viewer.page_span(&value);
            assert_eq!(viewer.editor().content(), value[start..end]);
        }

        tab.turn_form_page("f1", true);
        assert_eq!(tab.form_viewers["f1"].page(), 1);
        {
            let viewer = &tab.form_viewers["f1"];
            let (start, end) = viewer.page_span(&value);
            assert_eq!(viewer.editor().content(), value[start..end]);
        }
        tab.turn_form_page("f1", true);
        assert_eq!(tab.form_viewers["f1"].page(), 1, "clamps at last page");
        tab.turn_form_page("f1", false);
        assert_eq!(tab.form_viewers["f1"].page(), 0);

        // Typing in the page editor writes back into the field value at once.
        // (`Paste`, like the body-replacement path, needs no focus; character
        // input does, which a headless test can't provide.)
        assert!(!tab.modified);
        let _ = tab.update_form_viewer(
            "f1",
            &crate::ui::widgets::nyawit_editor::Msg::Paste("x".to_owned()),
        );
        assert_eq!(tab.form_fields[0].value.len(), value.len() + 1);
        assert!(tab.form_fields[0].value.contains('x'));
        assert!(tab.modified, "a content edit marks the tab modified");
        let (start, end) = tab.form_viewers["f1"].page_span(&tab.form_fields[0].value);
        assert_eq!(
            tab.form_viewers["f1"].editor().content(),
            tab.form_fields[0].value[start..end]
        );

        // Navigation is not a content edit: no write-back, no modified flag.
        let clean = tab.form_fields[0].value.clone();
        tab.modified = false;
        let _ = tab.update_form_viewer(
            "f1",
            &crate::ui::widgets::nyawit_editor::Msg::Action(nyawit_editor::Action::SelectAll),
        );
        assert_eq!(tab.form_fields[0].value, clean);
        assert!(!tab.modified);

        // The editor's own undo reverts the value through the same path.
        let _ = tab.update_form_viewer(
            "f1",
            &crate::ui::widgets::nyawit_editor::Msg::Action(nyawit_editor::Action::Undo),
        );
        assert_eq!(tab.form_fields[0].value, value);

        // Growing a page past the budget still pages cleanly: every byte
        // stays reachable and nothing is duplicated or lost.
        let _ = tab.update_form_viewer(
            "f1",
            &crate::ui::widgets::nyawit_editor::Msg::Action(nyawit_editor::Action::SelectAll),
        );
        let _ = tab.update_form_viewer(
            "f1",
            &crate::ui::widgets::nyawit_editor::Msg::Paste("y".repeat(VIEWER_PAGE_BYTES + 100)),
        );
        let grown = tab.form_fields[0].value.clone();
        assert!(grown.len() > VIEWER_PAGE_BYTES);
        tab.turn_form_page("f1", true);
        assert!(tab.form_viewers["f1"].page_count() > 1);
        let mut covered = String::new();
        let pages = tab.form_viewers["f1"].page_count();
        for page in 0..pages {
            tab.form_viewers
                .get_mut("f1")
                .expect("open")
                .show_page(&grown, page);
            covered.push_str(&tab.form_viewers["f1"].editor().content());
        }
        assert_eq!(
            covered, grown,
            "pages must tile the edited value exactly once"
        );

        // Toggling again collapses; unknown ids are no-ops.
        tab.toggle_form_expand("f1");
        assert!(!tab.form_viewers.contains_key("f1"));
        tab.toggle_form_expand("missing");
        tab.turn_form_page("missing", true);
        let _ = tab.update_form_viewer(
            "missing",
            &crate::ui::widgets::nyawit_editor::Msg::Action(nyawit_editor::Action::SelectAll),
        );
        tab.drop_form_expand("missing");
    }
}

#[cfg(test)]
mod start_tests {
    use super::*;

    #[test]
    fn a_blank_unsaved_tab_is_pristine_until_it_holds_something() {
        let mut tab = RequestTabState::new();
        assert!(tab.is_pristine());
        tab.url = "https://a.io".to_owned();
        assert!(!tab.is_pristine());
        let mut edited = RequestTabState::new();
        edited.modified = true;
        assert!(!edited.is_pristine());
        let mut saved = RequestTabState::new();
        saved.saved_as = Some(("c".to_owned(), "r".to_owned()));
        assert!(!saved.is_pristine());
    }

    #[test]
    fn the_start_card_shows_for_one_untouched_tab_and_returns_after_closing_the_last() {
        let mut tabs = TabManager::default();
        assert!(tabs.shows_start(), "first run");
        tabs.reveal_active();
        assert!(!tabs.shows_start(), "Ctrl L or a paste reveals the tab");
        tabs.close_tab(0);
        assert!(tabs.shows_start(), "closing the last tab is a fresh start");
        tabs.new_tab();
        assert!(!tabs.shows_start(), "two tabs");
        tabs.close_tab(0);
        assert!(!tabs.shows_start(), "a requested new tab is revealed");
    }

    #[test]
    fn undo_history_stays_within_its_byte_budget() {
        let mut tab = RequestTabState::new();
        tab.body_editor = make_nyawit_editor(&"x".repeat(UNDO_BYTES / 4), "txt");
        for _ in 0..8 {
            tab.checkpoint(Keeps::Body);
        }
        let held: usize = tab.undo.iter().map(EditSnapshot::bytes).sum();
        assert!(held <= UNDO_BYTES, "{held} bytes held");
        assert_eq!(
            tab.undo.len(),
            UNDO_BYTES / tab.undo[0].bytes(),
            "as many as fit"
        );
        for _ in 0..UNDO_ENTRIES + 10 {
            tab.checkpoint(Keeps::Fields);
        }
        assert_eq!(tab.undo.len(), UNDO_ENTRIES);
    }

    #[test]
    fn closing_a_tab_keeps_the_active_tab_active() {
        let mut tabs = TabManager::default();
        tabs.new_tab();
        tabs.new_tab();
        let ids: Vec<String> = tabs.tabs.iter().map(|t| t.id.clone()).collect();
        tabs.switch_to(1);
        tabs.close_tab(0);
        assert_eq!(tabs.active_tab().id, ids[1], "closing to the left");
        tabs.close_tab(1);
        assert_eq!(tabs.active_tab().id, ids[1], "closing to the right");
        tabs.close_tab(7);
        assert_eq!(tabs.tabs.len(), 1, "an index past the end closes nothing");
        tabs.close(&ids[0]);
        assert_eq!(tabs.tabs.len(), 1, "an id no longer open closes nothing");
    }

    #[test]
    fn opening_a_request_reveals_its_tab() {
        let mut tabs = TabManager::default();
        let req: SavedRequest = RequestTabState::new().to_request().into();
        tabs.open_request(&req);
        assert!(!tabs.shows_start());
        assert_eq!(
            tabs.tabs.len(),
            1,
            "replaces the startup placeholder instead of leaving two tabs"
        );
        assert_eq!(tabs.active, 0);
    }

    #[test]
    fn a_new_tab_of_a_kind_opens_on_its_scheme_with_its_title() {
        use crate::message::RequestKind;
        let mut tabs = TabManager::default();
        tabs.new_tab_of(RequestKind::WebSocket);
        assert_eq!(tabs.tabs.len(), 1, "replaces the startup placeholder");
        assert!(!tabs.shows_start());
        let tab = tabs.active_tab();
        assert_eq!(tab.kind(), RequestKind::WebSocket);
        assert_eq!(tab.url, "ws://");
        assert_eq!(tab.title, "New WebSocket Request");

        tabs.new_tab_of(RequestKind::Grpc);
        assert_eq!(tabs.tabs.len(), 2);
        assert_eq!(tabs.active_tab().url, "grpc://");
        assert_eq!(tabs.active_tab().title, "New gRPC Request");

        tabs.new_tab_of(RequestKind::Http);
        assert_eq!(tabs.active_tab().kind(), RequestKind::Http);
        assert_eq!(tabs.active_tab().url, "");
        assert_eq!(tabs.active_tab().title, "New Request");
    }

    #[test]
    fn converting_a_tab_rewrites_only_the_scheme() {
        use crate::message::RequestKind;
        let cases = [
            (
                "https://x.io:8443/a?b=1",
                RequestKind::WebSocket,
                "wss://x.io:8443/a?b=1",
            ),
            ("http://x.io/a", RequestKind::WebSocket, "ws://x.io/a"),
            ("ws://x.io/a", RequestKind::Http, "http://x.io/a"),
            ("wss://x.io/a", RequestKind::Sse, "sses://x.io/a"),
            ("sse://x.io/a", RequestKind::Grpc, "grpc://x.io/a"),
            ("grpcs://x.io/a", RequestKind::Http, "https://x.io/a"),
            ("x.io/a", RequestKind::WebSocket, "ws://x.io/a"),
            ("", RequestKind::Sse, "sse://"),
            ("", RequestKind::Http, ""),
        ];
        for (url, kind, want) in cases {
            let mut tab = RequestTabState::new();
            tab.set_url(url.to_owned());
            tab.set_kind(kind);
            assert_eq!(tab.url, want, "{url} -> {kind:?}");
            assert_eq!(tab.kind(), kind, "{url} -> {kind:?}");
            assert_eq!(tab.url_editor.text(), want, "the bar editor follows");
        }
    }
}

#[cfg(test)]
mod session_round_trip_tests {
    use super::*;

    fn restore(raw_body: &str) -> String {
        let mut tab = RequestTabState::new();
        tab.body_editor = make_nyawit_editor(raw_body, "json");
        let snap: TabSnapshot = (&tab).into();
        let encoded = serde_json::to_string(&snap).unwrap();
        let decoded: TabSnapshot = serde_json::from_str(&encoded).unwrap();
        let restored = make_nyawit_editor(&decoded.body, "json");
        restored.content()
    }

    #[test]
    fn pretty_json_survives_session_round_trip() {
        let raw = "{\n  \"name\": \"anime\",\n  \"tags\": [\"a\", \"b\"],\n  \"n\": 42\n}";
        assert_eq!(restore(raw), raw);
    }

    #[test]
    fn minified_json_survives_session_round_trip() {
        let raw = "{\"name\":\"anime\",\"tags\":[\"a\",\"b\"],\"n\":42}";
        assert_eq!(restore(raw), raw);
    }

    #[test]
    fn json_with_escapes_survives_session_round_trip() {
        let raw = "{\n  \"body\": \"line1\\nline2\",\n  \"q\": \"say \\\"hi\\\"\"\n}";
        assert_eq!(restore(raw), raw);
    }

    #[test]
    fn crlf_body_survives_session_round_trip() {
        let raw = "{\r\n  \"a\": 1\r\n}";
        assert_eq!(restore(raw), raw);
    }

    #[test]
    fn oauth_refresh_and_expiry_survive_the_session_round_trip() {
        let mut tab = RequestTabState::new();
        tab.oauth_access_token = "atok".into();
        tab.oauth_refresh_token = "rtok".into();
        tab.oauth_expires_at = Some(1_800_000_000);

        let snap: TabSnapshot = (&tab).into();
        let encoded = serde_json::to_string(&snap).unwrap();
        assert!(
            encoded.contains(r#""oauth_refresh_token":"rtok""#),
            "{encoded}"
        );
        assert!(
            encoded.contains(r#""oauth_expires_at":1800000000"#),
            "{encoded}"
        );

        let decoded: TabSnapshot = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.oauth_refresh_token, "rtok");
        assert_eq!(decoded.oauth_expires_at, Some(1_800_000_000));

        let restored = RequestTabState::from_snapshot(decoded);
        assert_eq!(restored.oauth_access_token, "atok");
        assert_eq!(restored.oauth_refresh_token, "rtok");
        assert_eq!(restored.oauth_expires_at, Some(1_800_000_000));

        // And back out through the model the tab sends and saves.
        let model = restored.to_request();
        assert_eq!(model.auth.oauth2.refresh_token, "rtok");
        assert_eq!(model.auth.oauth2.expires_at, Some(1_800_000_000));
    }

    #[test]
    fn enterprise_auth_survives_the_session_round_trip() {
        // Digest/NTLM/AWS/OAuth1 (and the newer OAuth2 grant fields) used
        // to be missing from `TabSnapshot`, so an edited tab silently lost
        // them on restart.
        let mut tab = RequestTabState::new();
        tab.digest_user = "digest-user".into();
        tab.digest_pass = "digest-pass".into();
        tab.ntlm_user = "ntlm-user".into();
        tab.ntlm_domain = "CORP".into();
        tab.aws_access_key_id = "AKIDEXAMPLE".into();
        tab.aws_secret_access_key = "aws-secret".into();
        tab.aws_region = "eu-west-1".into();
        tab.oauth1_consumer_key = "ck".into();
        tab.oauth1_consumer_secret = "cs".into();
        tab.oauth1_signature_method = "HMAC-SHA256".into();
        tab.oauth1_include_body_hash = true;
        tab.oauth_grant = "client_credentials".into();
        tab.oauth_credentials_placement = "body".into();
        tab.oauth_username = "owner".into();
        tab.oauth_password = "ownerpass".into();

        let snap: TabSnapshot = (&tab).into();
        let encoded = serde_json::to_string(&snap).unwrap();
        assert!(
            encoded.contains(r#""digest_user":"digest-user""#),
            "{encoded}"
        );
        assert!(
            encoded.contains(r#""oauth1_include_body_hash":true"#),
            "{encoded}"
        );

        let decoded: TabSnapshot = serde_json::from_str(&encoded).unwrap();
        let restored = RequestTabState::from_snapshot(decoded);
        let model = restored.to_request();
        assert_eq!(model.auth.digest.user, "digest-user");
        assert_eq!(model.auth.digest.pass, "digest-pass");
        assert_eq!(model.auth.ntlm.user, "ntlm-user");
        assert_eq!(model.auth.ntlm.domain, "CORP");
        assert_eq!(model.auth.aws_v4.access_key_id, "AKIDEXAMPLE");
        assert_eq!(model.auth.aws_v4.secret_access_key, "aws-secret");
        assert_eq!(model.auth.aws_v4.region, "eu-west-1");
        assert_eq!(model.auth.oauth1.consumer_key, "ck");
        assert_eq!(model.auth.oauth1.consumer_secret, "cs");
        assert_eq!(model.auth.oauth1.signature_method, "HMAC-SHA256");
        assert!(model.auth.oauth1.include_body_hash);
        assert_eq!(model.auth.oauth2.grant, "client_credentials");
        assert_eq!(model.auth.oauth2.credentials_placement, "body");
        assert_eq!(model.auth.oauth2.username, "owner");
        assert_eq!(model.auth.oauth2.password, "ownerpass");

        // A pre-field snapshot reads back as empty/false, not an error.
        let mut value: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        let object = value.as_object_mut().unwrap();
        for key in [
            "digest_user",
            "aws_access_key_id",
            "oauth1_consumer_key",
            "oauth_grant",
            "oauth1_include_body_hash",
        ] {
            object.remove(key);
        }
        let decoded: TabSnapshot = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.digest_user, "");
        assert_eq!(decoded.aws_access_key_id, "");
        assert_eq!(decoded.oauth1_consumer_key, "");
        assert_eq!(decoded.oauth_grant, "");
        assert!(!decoded.oauth1_include_body_hash);
    }

    #[test]
    fn protocol_configuration_survives_the_session_round_trip() {
        // The typed/picked WS/SSE/gRPC configuration used to be missing
        // from `TabSnapshot`, so an unsaved protocol tab came back
        // blank after a restart. Feeds, responses and the resolved
        // handshake headers must still never be persisted.
        let mut tab = RequestTabState::new();
        tab.set_url("grpc://localhost:50051".into());
        tab.ws.draft = "{\"ping\":true}".into();
        tab.ws.active_tab = WsConfigTab::Headers;
        tab.ws.headers = vec![("Authorization".into(), "Bearer ws-secret".into())];
        tab.ws
            .messages
            .push(WsMessage::text("ws-feed-secret", WsFrame::Received));
        tab.sse.active_tab = SseConfigTab::Auth;
        tab.sse.headers = vec![("Authorization".into(), "Bearer sse-secret".into())];
        tab.grpc.request_editor = NyawitEditor::new("{\"name\":\"Ada\"}", "json", false);
        tab.grpc.schema_path = "protos/greet.proto".into();
        tab.grpc.selected_service = Some("greet.v1.Greeter".into());
        tab.grpc.selected_method = Some("SayHello".into());
        tab.grpc.response_json = "{\"message\":\"grpc-response-secret\"}".into();
        tab.grpc.last_metadata = vec![("authorization".into(), "grpc-secret".into())];

        let snap: TabSnapshot = (&tab).into();
        let encoded = serde_json::to_string(&snap).unwrap();
        for secret in [
            "ws-secret",
            "ws-feed-secret",
            "sse-secret",
            "grpc-response-secret",
            "grpc-secret",
        ] {
            assert!(!encoded.contains(secret), "{secret} leaked into {encoded}");
        }

        let decoded: TabSnapshot = serde_json::from_str(&encoded).unwrap();
        // Deferred restore, as boot does it: protocol config is not
        // behind the lazy editors.
        let restored = RequestTabState::from_snapshot_deferred(decoded);
        assert_eq!(restored.ws.draft, "{\"ping\":true}");
        assert_eq!(restored.ws.active_tab, WsConfigTab::Headers);
        assert!(restored.ws.messages.is_empty(), "the feed starts empty");
        assert!(restored.ws.headers.is_empty());
        assert!(!restored.ws.connected && !restored.ws.connecting);
        assert_eq!(restored.sse.active_tab, SseConfigTab::Auth);
        assert!(restored.sse.headers.is_empty());
        assert!(restored.sse.events.is_empty());
        assert_eq!(restored.grpc.request_editor.content(), "{\"name\":\"Ada\"}");
        assert_eq!(restored.grpc.schema_path, "protos/greet.proto");
        assert_eq!(
            restored.grpc.selected_service.as_deref(),
            Some("greet.v1.Greeter")
        );
        assert_eq!(restored.grpc.selected_method.as_deref(), Some("SayHello"));
        assert!(restored.grpc.services.is_empty(), "starts undiscovered");
        assert_eq!(restored.grpc.response_json, "");
        assert!(restored.grpc.last_metadata.is_empty());

        // Defaults add nothing: a plain tab (gRPC editor at its "{}"
        // default) serializes without any protocol field, and a
        // pre-field snapshot reads back at the defaults.
        let plain: TabSnapshot = (&RequestTabState::new()).into();
        let value = serde_json::to_value(&plain).unwrap();
        for key in [
            "ws_draft",
            "ws_active_tab",
            "sse_active_tab",
            "grpc_request_json",
            "grpc_schema_path",
            "grpc_selected_service",
            "grpc_selected_method",
        ] {
            assert!(value.get(key).is_none(), "{key} must be skipped: {value}");
        }
        let restored = RequestTabState::from_snapshot(plain);
        assert_eq!(restored.grpc.request_editor.content(), "{}");
        assert_eq!(restored.ws.active_tab, WsConfigTab::Messages);
        assert_eq!(restored.sse.active_tab, SseConfigTab::Events);
    }

    #[test]
    fn a_deferred_tab_keeps_its_texts_until_materialized() {
        let mut tab = RequestTabState::new();
        tab.body_editor = make_nyawit_editor("{\"a\":1}", "json");
        tab.graphql_variables_editor = make_nyawit_editor("{\"id\":1}", "json");
        tab.pre_request_editor = NyawitEditor::new("env.set(\"a\", 1)", "js", false);
        tab.test_editor = NyawitEditor::new("test(\"ok\")", "js", false);
        tab.docs.clone_from(&"# Docs".to_owned());
        tab.docs_editor = NyawitEditor::new("# Docs", "md", false);

        let snap: TabSnapshot = (&tab).into();
        let mut restored = RequestTabState::from_snapshot_deferred(snap);
        assert!(
            restored.deferred_editors.is_some(),
            "editors are not built yet"
        );
        assert_eq!(
            restored.body_editor.content(),
            "",
            "placeholder editor until materialized"
        );

        // Reads that must see the text see the deferred texts.
        assert_eq!(restored.body_text(), "{\"a\":1}");
        let model = restored.to_request();
        assert_eq!(model.body.text, "{\"a\":1}");
        assert_eq!(model.body.graphql_variables, "{\"id\":1}");
        assert_eq!(model.scripts.pre_request, "env.set(\"a\", 1)");
        assert_eq!(model.scripts.test, "test(\"ok\")");
        assert_eq!(model.docs, "# Docs");

        // And a re-snapshot (session save) preserves them too.
        let snap: TabSnapshot = (&restored).into();
        assert_eq!(snap.body, "{\"a\":1}");
        assert_eq!(snap.graphql_variables, "{\"id\":1}");
        assert_eq!(snap.pre_request_script, "env.set(\"a\", 1)");
        assert_eq!(snap.test_script, "test(\"ok\")");
        assert_eq!(snap.docs, "# Docs");

        restored.materialize_editors();
        assert!(restored.deferred_editors.is_none());
        assert_eq!(restored.body_editor.content(), "{\"a\":1}");
        assert_eq!(restored.graphql_variables_editor.content(), "{\"id\":1}");
        assert_eq!(restored.pre_request_editor.content(), "env.set(\"a\", 1)");
        assert_eq!(restored.test_editor.content(), "test(\"ok\")");
        assert_eq!(restored.docs_editor.content(), "# Docs");
    }

    fn tab_with(url: &str) -> RequestTabState {
        let mut tab = RequestTabState::new();
        tab.set_url(url.to_owned());
        tab.revealed = true;
        tab
    }

    fn manager(urls: &[&str]) -> TabManager {
        TabManager {
            tabs: urls.iter().map(|u| tab_with(u)).collect(),
            active: 0,
            closed: Vec::new(),
        }
    }

    fn urls(tabs: &TabManager) -> Vec<&str> {
        tabs.tabs.iter().map(|t| t.url.as_str()).collect()
    }

    #[test]
    fn pinning_groups_first_and_survives_close_others() {
        let mut tabs = manager(&["https://a", "https://b", "https://c"]);
        let b = tabs.tabs[1].id.clone();
        tabs.toggle_pin(&b);
        assert_eq!(urls(&tabs), ["https://b", "https://a", "https://c"]);
        assert!(tabs.tabs[0].pinned);
        assert_eq!(tabs.active_tab().url, "https://a", "active stays active");

        let c = tabs.tabs[2].id.clone();
        let (closed, kept) = tabs.close_others(&c);
        assert_eq!((closed, kept.len()), (1, 0));
        assert_eq!(urls(&tabs), ["https://b", "https://c"], "pinned survives");

        tabs.toggle_pin(&b);
        assert!(!tabs.tabs[0].pinned);
    }

    #[test]
    fn close_others_and_right_keep_unsaved_tabs() {
        let mut tabs = manager(&["https://a", "https://b", "https://c", "https://d"]);
        tabs.tabs[2].modified = true;
        let a = tabs.tabs[0].id.clone();
        let (closed, kept) = tabs.close_to_right(&a);
        assert_eq!((closed, kept.len()), (2, 1));
        assert_eq!(urls(&tabs), ["https://a", "https://c"]);

        let (closed, kept) = tabs.close_others(&a);
        assert_eq!(
            (closed, kept.len()),
            (0, 1),
            "the unsaved tab is never dropped; it comes back for the prompt"
        );
        assert_eq!(tabs.tabs.len(), 2);
    }

    #[test]
    fn duplicate_is_an_unsaved_copy_after_the_original() {
        let mut tabs = manager(&["https://a", "https://b"]);
        tabs.tabs[0].saved_as = Some(("col".into(), "req".into()));
        let a = tabs.tabs[0].id.clone();
        assert!(tabs.duplicate(&a));
        assert_eq!(urls(&tabs), ["https://a", "https://a", "https://b"]);
        let copy = tabs.active_tab();
        assert_ne!(copy.id, a);
        assert!(copy.saved_as.is_none(), "saving the copy asks where");
        assert!(copy.modified && !copy.pinned);
    }

    #[test]
    fn closed_tabs_reopen_newest_first_and_move_stays_in_block() {
        let mut tabs = manager(&["https://a", "https://b", "https://c"]);
        let b = tabs.tabs[1].id.clone();
        tabs.toggle_pin(&b);
        // The pinned tab cannot move into the unpinned block.
        assert!(!tabs.move_tab(&b, 1));
        let a = tabs.tabs[1].id.clone();
        assert!(tabs.move_tab(&a, 1));
        assert_eq!(urls(&tabs), ["https://b", "https://c", "https://a"]);

        let c = tabs.tabs[1].id.clone();
        tabs.close(&c);
        assert_eq!(urls(&tabs), ["https://b", "https://a"]);
        assert!(tabs.reopen_closed());
        assert_eq!(tabs.active_tab().url, "https://c");
        assert!(!tabs.reopen_closed(), "the stack is drained");

        // A pristine placeholder never lands on the stack.
        let mut tabs = manager(&["https://a"]);
        tabs.tabs.push(RequestTabState::new());
        let pristine = tabs.tabs[1].id.clone();
        tabs.close(&pristine);
        assert!(tabs.closed.is_empty());
    }

    #[test]
    fn duplicating_a_pinned_tab_lands_after_the_pinned_block() {
        let mut tabs = manager(&["https://a", "https://b", "https://c"]);
        let a = tabs.tabs[0].id.clone();
        let b = tabs.tabs[1].id.clone();
        tabs.toggle_pin(&a);
        tabs.toggle_pin(&b);
        assert!(tabs.duplicate(&a));
        assert_eq!(
            urls(&tabs),
            ["https://a", "https://b", "https://a", "https://c"],
            "the unpinned copy never splits the pinned block"
        );
        assert!(tabs.tabs[0].pinned && tabs.tabs[1].pinned && !tabs.tabs[2].pinned);
        assert_eq!(tabs.active, 2);
    }

    #[test]
    fn close_left_all_and_saved_follow_bruno() {
        let mut tabs = manager(&["https://a", "https://b", "https://c", "https://d"]);
        let a = tabs.tabs[0].id.clone();
        tabs.toggle_pin(&a);
        tabs.tabs[2].modified = true;
        let d = tabs.tabs[3].id.clone();
        let (closed, dirty) = tabs.close_to_left(&d);
        assert_eq!(
            (closed, dirty.len()),
            (1, 1),
            "pinned a stays, dirty c prompts"
        );
        assert_eq!(urls(&tabs), ["https://a", "https://c", "https://d"]);

        let (closed, dirty) = tabs.close_saved();
        assert_eq!(
            (closed, dirty.len()),
            (2, 0),
            "saved tabs close, dirty stays"
        );
        assert_eq!(urls(&tabs), ["https://c"]);

        let (closed, dirty) = tabs.close_all();
        assert_eq!(
            (closed, dirty.len()),
            (0, 1),
            "even Close All prompts for dirty"
        );
        tabs.tabs[0].modified = false;
        let (closed, _) = tabs.close_all();
        assert_eq!(closed, 1);
        assert!(tabs.shows_start(), "closing the last tab is a fresh start");
    }

    #[test]
    fn open_request_matches_collection_and_reopen_focuses() {
        let mut req_a = SavedRequest::new_in_group("col-a".into(), None, "Same".into(), 0);
        req_a.id = "same-id".into();
        let mut req_b = SavedRequest::new_in_group("col-b".into(), None, "Same".into(), 0);
        req_b.id = "same-id".into();
        let mut tabs = TabManager::default();
        tabs.open_request(&req_a);
        tabs.open_request(&req_b);
        assert_eq!(tabs.tabs.len(), 2, "same id, other collection: its own tab");
        assert_eq!(
            tabs.active_tab().saved_as,
            Some(("col-b".into(), "same-id".into()))
        );
        tabs.open_request(&req_a);
        assert_eq!(tabs.tabs.len(), 2, "already open: focus, no duplicate");
        assert_eq!(tabs.active, 0);

        // Open in New Tab makes a second tab with the same identity;
        // a plain open still focuses the first.
        tabs.open_request_in_new_tab(&req_a);
        assert_eq!(tabs.tabs.len(), 3);
        tabs.open_request(&req_a);
        assert_eq!(tabs.active, 0);

        // Close the first col-a tab, reopen it from the sidebar, then
        // Reopen Closed focuses that tab instead of duplicating it.
        let first = tabs.tabs[0].id.clone();
        tabs.close(&first);
        tabs.open_request(&req_a);
        let count = tabs.tabs.len();
        assert!(tabs.reopen_closed());
        assert_eq!(tabs.tabs.len(), count, "no duplicate identity");
        assert_eq!(
            tabs.active_tab().saved_as,
            Some(("col-a".into(), "same-id".into()))
        );
    }

    #[test]
    fn pinned_survives_a_session_snapshot() {
        let mut tab = tab_with("https://a");
        tab.pinned = true;
        let snap: TabSnapshot = (&tab).into();
        let restored = RequestTabState::from_snapshot_deferred(snap);
        assert!(restored.pinned);
        // Sessions written before pinning still load, unpinned.
        let mut value = serde_json::to_value(TabSnapshot::from(&tab_with("https://a"))).unwrap();
        value.as_object_mut().unwrap().remove("pinned");
        let snap: TabSnapshot = serde_json::from_value(value).unwrap();
        assert!(!snap.pinned);
    }

    #[test]
    fn switching_to_a_deferred_tab_builds_its_editors() {
        let mut tab = RequestTabState::new();
        tab.body_editor = make_nyawit_editor("hello", "txt");
        let snap: TabSnapshot = (&tab).into();
        let deferred = RequestTabState::from_snapshot_deferred(snap);
        let mut tabs = TabManager {
            tabs: vec![RequestTabState::new(), deferred],
            active: 0,
            closed: Vec::new(),
        };

        tabs.switch_to(1);

        assert_eq!(tabs.active_tab().body_editor.content(), "hello");
        assert!(tabs.active_tab().deferred_editors.is_none());
    }

    #[test]
    fn oauth_refresh_and_expiry_are_absent_from_a_blank_tabs_snapshot() {
        let tab = RequestTabState::new();
        let snap: TabSnapshot = (&tab).into();
        let encoded = serde_json::to_string(&snap).unwrap();
        assert!(!encoded.contains("oauth_refresh_token"), "{encoded}");
        assert!(!encoded.contains("oauth_expires_at"), "{encoded}");

        // A pre-field snapshot reads back as empty/unknown.
        let mut value: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        value.as_object_mut().unwrap().remove("oauth_refresh_token");
        let decoded: TabSnapshot = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.oauth_refresh_token, "");
        assert_eq!(decoded.oauth_expires_at, None);
    }
}

#[cfg(test)]
mod example_tab_tests {
    use super::*;
    use crate::domain::collection::{ExampleRequest, ExampleResponse, RequestExample};

    fn example(name: &str) -> RequestExample {
        RequestExample {
            name: name.to_owned(),
            description: "ok case".to_owned(),
            request: ExampleRequest {
                method: HttpMethod::Get,
                url: "http://127.0.0.1:18787/ping".to_owned(),
                ..ExampleRequest::default()
            },
            response: ExampleResponse {
                status: 200,
                status_text: "OK".to_owned(),
                body_type: "json".to_owned(),
                body: r#"{"ok":true}"#.to_owned(),
                ..ExampleResponse::default()
            },
        }
    }

    fn request_with_examples() -> SavedRequest {
        let mut req = SavedRequest::new_in("col".to_owned(), "Untitled".to_owned());
        req.id = "req".to_owned();
        req.examples = vec![example("Success"), example("Failure")];
        req
    }

    #[test]
    fn opening_an_example_makes_a_read_only_tab_titled_with_its_name() {
        let req = request_with_examples();
        let mut tabs = TabManager::default();
        tabs.open_request(&req);
        tabs.open_example(&req, 0);

        assert_eq!(tabs.tabs.len(), 2, "request tab plus example tab");
        let tab = tabs.active_tab();
        assert!(tab.is_example());
        assert_eq!(tab.title, "Success");
        assert_eq!(tab.saved_as, None, "never resolves as the request");
        assert!(!tab.modified);
        let open = tab.example.as_ref().unwrap();
        assert_eq!(open.request_name, "Untitled");
        assert_eq!(open.index, 0);
        assert!(
            tab.response_editor.content().contains("\"ok\": true"),
            "response body pretty-printed: {}",
            tab.response_editor.content()
        );
    }

    #[test]
    fn an_example_opens_read_only_and_edits_only_on_request() {
        let req = request_with_examples();
        let mut tabs = TabManager::default();
        tabs.open_example(&req, 0);
        assert!(
            tabs.active_tab().example.as_ref().unwrap().edit.is_none(),
            "clicking an example shows Bruno's read-only view, not the edit form"
        );
        tabs.active_tab_mut().example.as_mut().unwrap().begin_edit();
        assert!(
            tabs.active_tab().example.as_ref().unwrap().edit.is_some(),
            "Edit Example is the separate step into the inline form"
        );
        // Reopening (session restore) lands read-only again.
        let snap: TabSnapshot = tabs.active_tab().into();
        let restored = RequestTabState::from_snapshot_deferred(snap);
        assert!(restored.example.as_ref().unwrap().edit.is_none());
    }

    #[test]
    fn opening_the_same_example_again_focuses_its_tab() {
        let req = request_with_examples();
        let mut tabs = TabManager::default();
        tabs.open_example(&req, 0);
        tabs.open_example(&req, 1);
        assert_eq!(tabs.tabs.len(), 2);
        let first = tabs.tabs[0].id.clone();

        tabs.open_example(&req, 0);
        assert_eq!(tabs.tabs.len(), 2, "no duplicate example tab");
        assert_eq!(tabs.active_tab().id, first);
        assert_eq!(tabs.active_tab().title, "Success");

        // The request itself still opens beside its examples.
        tabs.open_request(&req);
        assert_eq!(tabs.tabs.len(), 3);
        assert!(!tabs.active_tab().is_example());
    }

    #[test]
    fn one_git_diff_tab_follows_the_picked_file() {
        let mut tabs = TabManager::default();
        tabs.open_git_diff(
            "Acme / auth / login".into(),
            "collections/Acme/auth/login.yml".into(),
        );
        assert_eq!(tabs.tabs.len(), 1, "the start placeholder becomes it");
        assert!(tabs.active_tab().is_git_diff());
        assert_eq!(tabs.active_tab().title, "Acme / auth / login");
        assert!(!tabs.active_tab().is_pristine());
        assert!(!tabs.active_tab().modified);

        tabs.new_tab();
        tabs.open_git_diff("Acme / logout".into(), "collections/Acme/logout.yml".into());
        assert_eq!(tabs.tabs.len(), 2, "no second diff tab piles up");
        assert!(tabs.active_tab().is_git_diff(), "the diff tab is focused");
        assert_eq!(tabs.active_tab().title, "Acme / logout");
        assert_eq!(
            tabs.active_tab().git_diff_path.as_deref(),
            Some("collections/Acme/logout.yml")
        );

        // The session round trip reopens it as a diff tab on its file.
        let snap: TabSnapshot = tabs.active_tab().into();
        let encoded = serde_json::to_string(&snap).unwrap();
        let decoded: TabSnapshot = serde_json::from_str(&encoded).unwrap();
        let restored = RequestTabState::from_snapshot(decoded);
        assert!(restored.is_git_diff());
        assert_eq!(
            restored.git_diff_path.as_deref(),
            Some("collections/Acme/logout.yml")
        );
    }

    #[test]
    fn an_example_tab_survives_the_session_round_trip() {
        let req = request_with_examples();
        let mut tabs = TabManager::default();
        tabs.open_example(&req, 1);
        tabs.active_tab_mut().example.as_mut().unwrap().show_headers = true;

        let snap: TabSnapshot = tabs.active_tab().into();
        let encoded = serde_json::to_string(&snap).unwrap();
        let decoded: TabSnapshot = serde_json::from_str(&encoded).unwrap();
        let restored = RequestTabState::from_snapshot(decoded);

        assert!(restored.is_example(), "reopens as an example tab");
        assert_eq!(restored.title, "Failure");
        let open = restored.example.as_ref().unwrap();
        assert_eq!(open.index, 1);
        assert!(open.show_headers);
        assert!(restored.response_editor.content().contains("\"ok\""));
    }
}
