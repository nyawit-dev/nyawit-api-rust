use iced::{Task, clipboard};

use crate::app::AppState;
use crate::domain::response::HttpResponse;
use crate::message::{Message, ResponseMsg, ResponseTab};
use crate::services::format::{self, BodySearch};
use crate::state::tabs::RequestTabState;

pub(super) fn handle(state: &mut AppState, msg: ResponseMsg) -> Task<Message> {
    match msg {
        ResponseMsg::TabSelected(t) => {
            state.tabs.active_tab_mut().active_response_tab = t;
        }
        ResponseMsg::CopyBody => {
            let tab = state.tabs.active_tab();
            // Prefer the real response body over the editor's content: for a
            // large response the editor only holds a clamped prefix (see
            // `set_viewer_content`), and copying that would silently hand back
            // truncated data. The editor is the fallback, since it is what holds
            // the pretty-printed form the user is actually looking at.
            let body = match tab.response.as_ref() {
                Some(resp) if !resp.body.is_empty() && tab.response_truncated_bytes.is_some() => {
                    resp.body.clone()
                }
                _ => {
                    let editor_text = tab.response_editor.content();
                    if editor_text.is_empty() {
                        tab.response
                            .as_ref()
                            .map_or_else(Default::default, |r| r.body.clone())
                    } else {
                        editor_text
                    }
                }
            };
            state.status_message = Some("Copied!".to_owned());
            return clipboard::write::<Message>(body);
        }
        ResponseMsg::SaveBody => {
            let tab = state.tabs.active_tab();
            let Some(resp) = tab.response.as_ref() else {
                return Task::none();
            };
            // Binary bodies keep their bytes separately; text bodies are
            // their own bytes. Either way, only save when the full body is
            // still in memory — oversized downloads are truncated or dropped
            // and saving those would silently write partial data.
            let data = if resp.is_binary {
                resp.binary_data.clone()
            } else if resp.body_stored {
                None
            } else {
                Some(resp.body.as_bytes().to_vec())
            };
            let Some(bytes) = data else {
                state.status_message = Some(
                    "This response was too large to keep in memory, so it can't be saved here."
                        .to_owned(),
                );
                return Task::none();
            };
            let file_name = suggested_file_name(resp);

            return Task::perform(
                async move {
                    let file = rfd::AsyncFileDialog::new()
                        .set_file_name(&file_name)
                        .set_title("Save response body")
                        .save_file()
                        .await?;
                    match tokio::fs::write(file.path(), &bytes).await {
                        Ok(()) => Some(Ok(file.path().to_string_lossy().to_string())),
                        Err(e) => Some(Err(e.to_string())),
                    }
                },
                |result| match result {
                    Some(Ok(path)) => Message::Response(ResponseMsg::BodySaved(Ok(path))),
                    Some(Err(e)) => Message::Response(ResponseMsg::BodySaved(Err(e))),
                    None => Message::App(crate::message::AppMsg::Noop),
                },
            );
        }
        ResponseMsg::BodySaved(Ok(path)) => {
            state.status_message = Some(format!("Response saved to {path}"));
        }
        ResponseMsg::BodySaved(Err(e)) => {
            state.status_message = Some(format!("Could not save response: {e}"));
        }
        ResponseMsg::OpenBodyInBrowser => {
            let tab = state.tabs.active_tab();
            let Some(resp) = tab.response.as_ref() else {
                return Task::none();
            };
            if resp.is_binary || resp.body_stored {
                state.status_message =
                    Some("Only complete text responses can be opened in the browser.".to_owned());
                return Task::none();
            }
            let html = resp.body.clone();
            // Write to a temp file and hand it to the system opener. This
            // gives a fully rendered page (CSS and scripts included, in the
            // browser's own sandbox) without embedding a web engine; relative
            // assets won't resolve, since the file has no original URL base.
            return Task::perform(
                async move {
                    let path = std::env::temp_dir().join(format!(
                        "nyawit-preview-{}-{}.html",
                        std::process::id(),
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_millis())
                    ));
                    tokio::fs::write(&path, html.as_bytes())
                        .await
                        .map_err(|e| e.to_string())?;
                    open::that(&path).map_err(|e| e.to_string())?;
                    Ok(())
                },
                |result| Message::Response(ResponseMsg::BodyOpened(result)),
            );
        }
        ResponseMsg::BodyOpened(Ok(())) => {
            state.status_message = Some("HTML opened in your browser".to_owned());
        }
        ResponseMsg::BodyOpened(Err(e)) => {
            state.status_message = Some(format!("Could not open browser: {e}"));
        }
        ResponseMsg::ViewerEdited(msg) => {
            use crate::ui::widgets::nyawit_editor::Msg as EditorMessage;
            let tab = state.tabs.active_tab_mut();
            // The editor's own find would only search the page it holds
            // (large bodies are paged), so its search shortcuts drive the
            // app's whole-body find bar instead (issue #71).
            match msg {
                EditorMessage::OpenSearch => {
                    return open_search(tab);
                }
                EditorMessage::FindNext | EditorMessage::FindPrevious => {
                    if !tab.viewer_search.open || tab.viewer_search.query.is_empty() {
                        return open_search(tab);
                    }
                    return step_search(tab, matches!(msg, EditorMessage::FindNext));
                }
                // Escape in the viewer closes the bar; the editor still gets
                // the message below (it also collapses extra cursors).
                EditorMessage::CloseSearch if tab.viewer_search.open => {
                    tab.viewer_search.close();
                }
                _ => {}
            }
            // Keep mouse selection, navigation, scrolling, and Copy working,
            // while rejecting actions that would modify the response preview.
            // (The Nyawit editor is also constructed read-only; this is the
            // app-level guard.)
            if msg.edits_content() {
                return Task::none();
            }
            // The user moved on their own: the next Enter/F3 continues from
            // where they are now, not from the last match.
            if matches!(
                msg,
                EditorMessage::Click { .. }
                    | EditorMessage::Action(
                        nyawit_editor::Action::MoveLeft { .. }
                            | nyawit_editor::Action::MoveRight { .. }
                            | nyawit_editor::Action::MoveUp { .. }
                            | nyawit_editor::Action::MoveDown { .. }
                            | nyawit_editor::Action::MoveLineStart { .. }
                            | nyawit_editor::Action::MoveLineEnd { .. }
                            | nyawit_editor::Action::MoveDocumentStart { .. }
                            | nyawit_editor::Action::MoveDocumentEnd { .. }
                            | nyawit_editor::Action::SelectAll
                    )
            ) {
                tab.viewer_search.forget_position();
            }
            let scrolled = matches!(msg, EditorMessage::Scrolled { .. });
            let task = tab
                .response_editor
                .update(&msg)
                .map(|m| Message::Response(ResponseMsg::ViewerEdited(m)));
            // A match on another page was revealed into a freshly built page
            // editor, which only now learns its real viewport size. Reveal
            // once more with real metrics so the match lands in view.
            if scrolled
                && let Some(at) = tab.viewer_search.reveal_pending.take()
                && at.elapsed() < REVEAL_RETRY_WINDOW
            {
                return Task::batch([task, reveal_current(tab)]);
            }
            return task;
        }
        ResponseMsg::ViewerPagePrev => {
            let tab = state.tabs.active_tab_mut();
            let page = tab.viewer_page.saturating_sub(1);
            tab.show_viewer_page(page);
            tab.viewer_search.forget_position();
        }
        ResponseMsg::ViewerPageNext => {
            let tab = state.tabs.active_tab_mut();
            let page = (tab.viewer_page + 1).min(tab.viewer_page_count().saturating_sub(1));
            tab.show_viewer_page(page);
            tab.viewer_search.forget_position();
        }
        ResponseMsg::FailureDetailsToggled => {
            let tab = state.tabs.active_tab_mut();
            tab.failure_details_open = !tab.failure_details_open;
        }
        ResponseMsg::SaveAsExample => save_as_example(state),
        ResponseMsg::ExampleNameChanged(name) => {
            if let Some(dialog) = state.example_dialog.as_mut() {
                dialog.name = name;
            }
        }
        ResponseMsg::ExampleDescriptionChanged(description) => {
            if let Some(dialog) = state.example_dialog.as_mut() {
                dialog.description = description;
            }
        }
        ResponseMsg::ExampleSaveConfirmed => confirm_example(state),
        ResponseMsg::ExampleDialogClosed => state.example_dialog = None,
        ResponseMsg::ExampleDeleted => delete_example(state),
        ResponseMsg::ExampleTried => try_example(state),
        ResponseMsg::ExampleEditOpened => edit_example(state),
        ResponseMsg::ExamplePaneSelected(headers) => {
            if let Some(example) = &mut state.tabs.active_tab_mut().example {
                example.show_headers = headers;
            }
        }
        ResponseMsg::ExampleRequestBodyEdited(msg) => {
            if let Some(example) = &mut state.tabs.active_tab_mut().example {
                return example
                    .request_body_editor
                    .update(&msg)
                    .map(|m| Message::Response(ResponseMsg::ExampleRequestBodyEdited(m)));
            }
        }
        ResponseMsg::SearchOpen => {
            let tab = state.tabs.active_tab_mut();
            if tab.is_loading || tab.response.as_ref().is_none_or(|r| r.error.is_some()) {
                return Task::none();
            }
            tab.active_response_tab = ResponseTab::Body;
            return open_search(tab);
        }
        ResponseMsg::SearchClose => return close_search(state.tabs.active_tab_mut()),
        ResponseMsg::SearchQueryChanged(query) => {
            let tab = state.tabs.active_tab_mut();
            if tab.viewer_full.len() <= format::SEARCH_AS_YOU_TYPE_BYTES {
                return refine_search(tab, |search, text| search.set_query(text, &query));
            }
            let edit = tab.viewer_search.defer_query(&query);
            let tab_id = tab.id.clone();
            return Task::perform(
                async { tokio::time::sleep(format::SEARCH_SETTLE).await },
                move |()| Message::Response(ResponseMsg::SearchSettled { tab_id, edit }),
            );
        }
        ResponseMsg::SearchSettled { tab_id, edit } => {
            if let Some(tab) = state.tabs.get_mut(&tab_id)
                && tab.viewer_search.unscanned == Some(edit)
            {
                return refine_search(tab, BodySearch::rescan);
            }
        }
        ResponseMsg::SearchToggleCase => {
            return refine_search(state.tabs.active_tab_mut(), BodySearch::toggle_case);
        }
        ResponseMsg::SearchNext => return step_search(state.tabs.active_tab_mut(), true),
        ResponseMsg::SearchPrev => return step_search(state.tabs.active_tab_mut(), false),
        ResponseMsg::ConsoleEdited(action) => {
            if !action.is_edit() {
                state.tabs.active_tab_mut().console_editor.perform(action);
            }
        }
        ResponseMsg::CopyConsole => {
            state.status_message = Some("Copied!".to_owned());
            return clipboard::write::<Message>(crate::state::console::full_text(
                &state.tabs.active_tab().script_logs,
            ));
        }
        ResponseMsg::ClearConsole => state.tabs.active_tab_mut().set_script_logs(Vec::new()),
    }
    Task::none()
}

/// How long after a page-switching reveal the first `Scrolled` of the new
/// page editor still counts as its initial layout (see `reveal_pending`).
const REVEAL_RETRY_WINDOW: std::time::Duration = std::time::Duration::from_secs(2);

/// Show the find bar and move the keyboard into its field. The viewer drops
/// focus first: its focus is tracked separately from iced's, and a viewer
/// that still thought it was focused would also act on the keys typed into
/// the field (arrows, Ctrl+A, Escape).
fn open_search(tab: &mut RequestTabState) -> Task<Message> {
    tab.viewer_search.open(&tab.viewer_full);
    tab.response_editor.lose_focus();
    let id = crate::ui::response::body::SEARCH_INPUT_ID;
    Task::batch([
        iced::widget::operation::focus(id),
        iced::widget::operation::select_all(id),
    ])
}

/// Hide the find bar and give the keyboard back to the viewer, leaving the
/// last match selected there (so Ctrl+C copies it).
fn close_search(tab: &mut RequestTabState) -> Task<Message> {
    tab.viewer_search.close();
    tab.response_editor.request_focus();
    tab.response_editor
        .update(&crate::ui::widgets::nyawit_editor::Msg::FocusGained)
        .map(|m| Message::Response(ResponseMsg::ViewerEdited(m)))
}

/// Rescan with `rescan`, refining in place: keep the current match while it
/// still matches, else move to the next one after it (or after the cursor
/// when there is none yet) — not back to the top.
fn refine_search(
    tab: &mut RequestTabState,
    rescan: impl FnOnce(&mut BodySearch, &str),
) -> Task<Message> {
    let anchor = search_anchor(tab);
    rescan(&mut tab.viewer_search, &tab.viewer_full);
    if tab.viewer_search.select_from(anchor).is_some() {
        return reveal_current(tab);
    }
    Task::none()
}

/// Next/previous match across all pages, wrapping at either end. A query
/// still waiting for its scan lands on its first match instead.
fn step_search(tab: &mut RequestTabState, forward: bool) -> Task<Message> {
    if tab.viewer_search.unscanned.is_some() {
        return refine_search(tab, BodySearch::rescan);
    }
    let anchor = viewer_cursor_offset(tab);
    if tab.viewer_search.step(forward, anchor).is_none() {
        return Task::none();
    }
    reveal_current(tab)
}

/// Where a changed query starts looking: the current match if there is one
/// (typing refines it in place), else the viewer cursor.
fn search_anchor(tab: &RequestTabState) -> usize {
    tab.viewer_search
        .current_range()
        .map_or_else(|| viewer_cursor_offset(tab), |r| r.start)
}

/// Byte offset in `viewer_full` of the viewer's cursor.
fn viewer_cursor_offset(tab: &RequestTabState) -> usize {
    let (start, end) = tab.viewer_page_span();
    let page = tab.viewer_full.get(start..end).unwrap_or("");
    let (line, col) = tab.response_editor.cursor_position();
    start + format::offset_in_page(page, line, col)
}

/// Bring the current match into the viewer: switch to the page holding it
/// (rebuilding the page editor), then select it there, which scrolls it into
/// view. Offsets are mapped to the page buffer's line and `char` column —
/// the editor's coordinates.
fn reveal_current(tab: &mut RequestTabState) -> Task<Message> {
    let Some(range) = tab.viewer_search.current_range() else {
        return Task::none();
    };
    let (pos, chars) = format::match_selection(&tab.viewer_full, &tab.viewer_page_starts, range);
    if pos.page != tab.viewer_page {
        tab.show_viewer_page(pos.page);
        tab.viewer_search.reveal_pending = Some(std::time::Instant::now());
    }
    select_in_viewer(&mut tab.response_editor, pos.line, pos.col, chars)
}

/// Select `chars` characters from (`line`, `col`) in the viewer editor and
/// scroll them into view. The Nyawit editor takes a direct selection, so
/// this is one call instead of the caret-jump-plus-Shift+Right dance the
/// old widget needed.
fn select_in_viewer(
    editor: &mut crate::ui::widgets::nyawit_editor::NyawitEditor,
    line: usize,
    col: usize,
    chars: usize,
) -> Task<Message> {
    editor.select_range(line, col, chars);
    Task::none()
}

/// Best-effort default filename for saving a binary response. Prefers the
/// server's `Content-Disposition` filename, then picks an extension from the
/// content type, so a PDF saves as `response.pdf` rather than `response.bin`.
fn suggested_file_name(resp: &HttpResponse) -> String {
    if let Some(disposition) = header(resp, "content-disposition")
        && let Some(name) = filename_from_disposition(disposition)
    {
        return name;
    }

    let content_type = header(resp, "content-type").unwrap_or_default();
    format!("response.{}", extension_for_content_type(content_type))
}

fn header<'a>(resp: &'a HttpResponse, name: &str) -> Option<&'a str> {
    resp.headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn filename_from_disposition(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    let start = lower.find("filename=")? + "filename=".len();
    let rest = value.get(start..)?.trim_start();
    let name = if let Some(quoted) = rest.strip_prefix('"') {
        quoted.split('"').next().unwrap_or(quoted)
    } else {
        rest.split(';').next().unwrap_or(rest).trim()
    };
    sanitize_file_name(name)
}

/// Keep just the final path component and drop control characters, so a
/// malicious header can't steer the save dialog out of the chosen folder.
fn sanitize_file_name(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = base.chars().filter(|c| !c.is_control()).collect();
    let cleaned = cleaned.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

fn extension_for_content_type(content_type: &str) -> &'static str {
    let content_type = content_type.to_ascii_lowercase();
    if content_type.contains("pdf") {
        "pdf"
    } else if content_type.contains("zip") {
        "zip"
    } else if content_type.contains("png") {
        "png"
    } else if content_type.contains("jpeg") || content_type.contains("jpg") {
        "jpg"
    } else if content_type.contains("gif") {
        "gif"
    } else if content_type.contains("webp") {
        "webp"
    } else if content_type.contains("svg") {
        "svg"
    } else if content_type.contains("json") {
        "json"
    } else if content_type.contains("html") {
        "html"
    } else if content_type.contains("xml") {
        "xml"
    } else if content_type.contains("text") {
        "txt"
    } else {
        "bin"
    }
}

#[cfg(test)]
mod body_search_tests {
    use super::*;
    use crate::consts::VIEWER_PAGE_BYTES;
    use crate::test_support::TempDir;
    use crate::ui::widgets::nyawit_editor::Msg as EditorMessage;

    /// A JSON-ish body of several viewer pages with "Needle" on page 1 and
    /// "needle" on the last page, plus a scratch app state showing it.
    fn paged_state() -> (AppState, TempDir, String) {
        let dir = TempDir::new("search");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        // ~1.5 pages per filler block, so the first needle lands past page 0.
        let line = "  {\"id\": 1, \"name\": \"filler\"},\n";
        let filler = line.repeat(VIEWER_PAGE_BYTES * 3 / 2 / line.len());
        let body = format!(
            "[\n{filler}  {{\"€\": \"Needle one\"}},\n{filler}{filler}  {{\"€\": \"needle two\"}}\n]"
        );
        let tab = state.tabs.active_tab_mut();
        tab.response = Some(HttpResponse::default());
        tab.set_viewer_content(body.clone(), true);
        assert!(state.tabs.active_tab().viewer_page_count() >= 3);
        (state, dir, body)
    }

    fn send(state: &mut AppState, msg: ResponseMsg) {
        let _ = handle(state, msg);
    }

    /// Types `query` into the find bar, then pauses so it gets scanned.
    fn search_for(state: &mut AppState, query: &str) {
        send(state, ResponseMsg::SearchQueryChanged(query.into()));
        let tab = state.tabs.active_tab();
        if let Some(edit) = tab.viewer_search.unscanned {
            send(
                state,
                ResponseMsg::SearchSettled {
                    tab_id: tab.id.clone(),
                    edit,
                },
            );
        }
    }

    /// What the viewer has selected, read back from its page buffer: the
    /// caret ends at the match end after the Shift+Right selection.
    fn selected_word(tab: &RequestTabState, chars: usize) -> String {
        let (line, col) = tab.response_editor.cursor_position();
        let content = tab.response_editor.content();
        let text = content.split('\n').nth(line).unwrap_or("");
        text.chars().skip(col - chars).take(chars).collect()
    }

    #[test]
    fn ctrl_f_in_the_viewer_opens_the_whole_body_find_bar() {
        let (mut state, _dir, _) = paged_state();
        send(
            &mut state,
            ResponseMsg::ViewerEdited(EditorMessage::OpenSearch),
        );
        assert!(state.tabs.active_tab().viewer_search.open);

        // Escape in the viewer closes it again.
        send(
            &mut state,
            ResponseMsg::ViewerEdited(EditorMessage::CloseSearch),
        );
        assert!(!state.tabs.active_tab().viewer_search.open);
    }

    /// Issue #71: typing a query must find matches on pages other than the
    /// one shown, and stepping must switch pages and wrap around.
    #[test]
    fn matches_on_other_pages_are_found_and_navigated_with_wraparound() {
        let (mut state, _dir, body) = paged_state();
        send(&mut state, ResponseMsg::SearchOpen);
        search_for(&mut state, "NEEDLE");

        let tab = state.tabs.active_tab();
        assert_eq!(tab.viewer_search.matches.len(), 2, "both pages searched");
        let first_page =
            format::locate_in_pages(&body, &tab.viewer_page_starts, body.find("Needle").unwrap())
                .page;
        let last_page = tab.viewer_page_count() - 1;
        assert!(first_page > 0, "first match is not on the initial page");
        assert_eq!(
            tab.viewer_page, first_page,
            "typing jumps to the first match"
        );
        assert_eq!(tab.viewer_search.counter().as_deref(), Some("1 / 2"));
        assert_eq!(selected_word(tab, 6), "Needle");

        send(&mut state, ResponseMsg::SearchNext);
        let tab = state.tabs.active_tab();
        assert_eq!(tab.viewer_page, last_page);
        assert_eq!(tab.viewer_search.counter().as_deref(), Some("2 / 2"));
        assert_eq!(selected_word(tab, 6), "needle");

        // F3 in the viewer steps the same whole-body search, wrapping.
        send(
            &mut state,
            ResponseMsg::ViewerEdited(EditorMessage::FindNext),
        );
        let tab = state.tabs.active_tab();
        assert_eq!(tab.viewer_page, first_page, "next wraps to the first match");
        assert_eq!(tab.viewer_search.counter().as_deref(), Some("1 / 2"));

        send(&mut state, ResponseMsg::SearchPrev);
        let tab = state.tabs.active_tab();
        assert_eq!(
            tab.viewer_page, last_page,
            "previous wraps to the last match"
        );
        assert_eq!(tab.viewer_search.counter().as_deref(), Some("2 / 2"));
    }

    #[test]
    fn case_toggle_and_no_results() {
        let (mut state, _dir, _) = paged_state();
        send(&mut state, ResponseMsg::SearchOpen);
        search_for(&mut state, "needle");
        send(&mut state, ResponseMsg::SearchToggleCase);
        let tab = state.tabs.active_tab();
        assert_eq!(tab.viewer_search.matches.len(), 1, "only the lowercase one");
        assert_eq!(selected_word(tab, 6), "needle");

        search_for(&mut state, "absent");
        let tab = state.tabs.active_tab();
        assert_eq!(tab.viewer_search.counter().as_deref(), Some("No results"));
        send(&mut state, ResponseMsg::SearchNext); // must be a harmless no-op
    }

    /// A new response replaces the searched text: the old match index is
    /// dropped and the open bar's counter reflects the new body.
    #[test]
    fn new_viewer_content_resets_the_search() {
        let (mut state, _dir, _) = paged_state();
        send(&mut state, ResponseMsg::SearchOpen);
        search_for(&mut state, "needle");
        assert!(state.tabs.active_tab().viewer_search.current.is_some());

        let tab = state.tabs.active_tab_mut();
        tab.set_viewer_content(
            "{\"needle\": 1, \"other\": \"needle\", \"x\": \"NEEDLE\"}".to_owned(),
            true,
        );
        assert_eq!(tab.viewer_search.current, None);
        assert_eq!(tab.viewer_search.counter().as_deref(), Some("3 results"));
        assert_eq!(tab.viewer_page, 0);
    }

    /// Search state is viewer chrome, not part of the saved session.
    #[test]
    fn search_messages_do_not_dirty_the_session() {
        for msg in [
            ResponseMsg::SearchOpen,
            ResponseMsg::SearchClose,
            ResponseMsg::SearchQueryChanged("x".into()),
            ResponseMsg::SearchSettled {
                tab_id: "t".into(),
                edit: 1,
            },
            ResponseMsg::SearchToggleCase,
            ResponseMsg::SearchNext,
            ResponseMsg::SearchPrev,
        ] {
            assert!(!super::super::marks_session_dirty(&Message::Response(msg)));
        }
    }

    /// Typing over a body too big to scan per keystroke only stores the
    /// query; the scan runs once, for the last edit, when typing settles —
    /// or at once when Enter asks for a match.
    #[test]
    fn a_large_body_is_scanned_once_typing_settles() {
        let (mut state, _dir, _) = paged_state();
        assert!(state.tabs.active_tab().viewer_full.len() > format::SEARCH_AS_YOU_TYPE_BYTES);
        send(&mut state, ResponseMsg::SearchOpen);
        send(&mut state, ResponseMsg::SearchQueryChanged("n".into()));
        let first = state
            .tabs
            .active_tab()
            .viewer_search
            .unscanned
            .expect("deferred");
        send(&mut state, ResponseMsg::SearchQueryChanged("needle".into()));
        let tab_id = state.tabs.active_tab().id.clone();

        let search = &state.tabs.active_tab().viewer_search;
        assert_eq!(search.query, "needle", "the field shows what was typed");
        assert!(search.matches.is_empty(), "nothing scanned yet");
        assert_eq!(search.counter(), None, "no stale count while typing");

        send(
            &mut state,
            ResponseMsg::SearchSettled {
                tab_id: tab_id.clone(),
                edit: first,
            },
        );
        assert!(
            state.tabs.active_tab().viewer_search.matches.is_empty(),
            "a superseded edit is not scanned"
        );

        send(&mut state, ResponseMsg::SearchNext);
        let tab = state.tabs.active_tab();
        assert_eq!(tab.viewer_search.matches.len(), 2);
        assert_eq!(
            tab.viewer_search.counter().as_deref(),
            Some("1 / 2"),
            "Enter lands on the first match"
        );
        assert_eq!(selected_word(tab, 6), "Needle");

        assert_eq!(state.tabs.active_tab().viewer_search.unscanned, None);
        send(
            &mut state,
            ResponseMsg::SearchSettled {
                tab_id,
                edit: first + 1,
            },
        );
        assert_eq!(
            state.tabs.active_tab().viewer_search.counter().as_deref(),
            Some("1 / 2"),
            "a late settle changes nothing"
        );
    }

    #[test]
    fn a_small_body_is_searched_as_you_type() {
        let (mut state, _dir, _) = paged_state();
        state
            .tabs
            .active_tab_mut()
            .set_viewer_content("{\"needle\": 1}".to_owned(), true);
        send(&mut state, ResponseMsg::SearchOpen);
        send(&mut state, ResponseMsg::SearchQueryChanged("needle".into()));
        let search = &state.tabs.active_tab().viewer_search;
        assert_eq!(search.unscanned, None);
        assert_eq!(search.counter().as_deref(), Some("1 / 1"));
    }

    /// Ctrl+F reaches the app only when no editor took it; without a
    /// response there is nothing to search.
    #[test]
    fn search_opens_only_over_a_response() {
        let (mut state, _dir, _) = paged_state();
        state.tabs.active_tab_mut().response = None;
        send(&mut state, ResponseMsg::SearchOpen);
        assert!(!state.tabs.active_tab().viewer_search.open);

        state.tabs.active_tab_mut().response = Some(HttpResponse::default());
        state.tabs.active_tab_mut().active_response_tab = ResponseTab::Headers;
        send(&mut state, ResponseMsg::SearchOpen);
        let tab = state.tabs.active_tab();
        assert!(tab.viewer_search.open);
        assert_eq!(tab.active_response_tab, ResponseTab::Body);
    }

    /// Alt+↑/↓, Shift+Alt+↑/↓ and Ctrl+/ edit lines in a code editor; the
    /// viewer shows the response, and Copy body copies what it shows.
    #[test]
    fn line_shortcuts_leave_the_response_as_received() {
        let (mut state, _dir, _) = paged_state();
        state
            .tabs
            .active_tab_mut()
            .set_viewer_content("{\n  \"a\": 1,\n  \"b\": 2\n}".to_owned(), true);
        let shown = state.tabs.active_tab().response_editor.content();
        for msg in [
            EditorMessage::Action(nyawit_editor::Action::InsertChar('x')),
            EditorMessage::Action(nyawit_editor::Action::DeleteBackward),
            EditorMessage::Action(nyawit_editor::Action::ToggleLineComment),
            EditorMessage::Paste("x".to_owned()),
            EditorMessage::Cut,
        ] {
            send(
                &mut state,
                ResponseMsg::ViewerEdited(EditorMessage::Action(nyawit_editor::Action::MoveDown {
                    extend: false,
                })),
            );
            send(&mut state, ResponseMsg::ViewerEdited(msg.clone()));
            assert_eq!(
                state.tabs.active_tab().response_editor.content(),
                shown,
                "{msg:?}"
            );
        }
    }
}

#[cfg(test)]
mod console_tests {
    use iced::widget::text_editor::{Action, Edit};
    use nyawit_core::script::{ScriptLog, ScriptSource};

    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn the_console_selects_but_never_edits_and_clear_empties_it() {
        let dir = TempDir::new("console");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let logs = vec![ScriptLog {
            source: ScriptSource::Test,
            text: "hi".into(),
        }];
        state.tabs.active_tab_mut().set_script_logs(logs.clone());

        for action in [
            Action::SelectAll,
            Action::Edit(Edit::Insert('x')),
            Action::Edit(Edit::Delete),
        ] {
            let _ = handle(&mut state, ResponseMsg::ConsoleEdited(action));
        }
        let tab = state.tabs.active_tab();
        assert_eq!(tab.console_editor.text(), "[test] hi");
        assert_eq!(
            tab.console_editor.selection().as_deref(),
            Some("[test] hi"),
            "Ctrl+A still selects"
        );
        assert_eq!(tab.script_logs, logs);

        let _ = handle(&mut state, ResponseMsg::ClearConsole);
        let tab = state.tabs.active_tab();
        assert!(tab.script_logs.is_empty());
        assert_eq!(tab.console_editor.text(), "");
    }
}

/// Bruno's Save Response: opens the name dialog for an example on the
/// active tab's saved request. An unsaved tab has nowhere to keep it.
fn save_as_example(state: &mut AppState) {
    let tab = state.tabs.active_tab();
    if tab.is_example() {
        return;
    }
    let Some((collection_id, request_id)) = tab.saved_as.clone() else {
        state.status_message =
            Some("Save the request first: examples live on the saved request".to_owned());
        return;
    };
    if tab.response.as_ref().is_none_or(|r| r.error.is_some()) {
        return;
    }
    let count = state
        .requests
        .get(&collection_id)
        .and_then(|requests| requests.iter().find(|r| r.id == request_id))
        .map_or(0, |request| request.examples.len());
    state.example_dialog = Some(crate::state::sidebar::ExampleDialog {
        collection_id,
        request_id,
        index: None,
        name: if count == 0 {
            "example".to_owned()
        } else {
            format!("example {}", count + 1)
        },
        description: String::new(),
    });
}

/// Bruno's Edit Example: the example dialog over the open example
/// tab, for rename, description and delete.
fn edit_example(state: &mut AppState) {
    let Some(open) = &state.tabs.active_tab().example else {
        return;
    };
    state.example_dialog = Some(crate::state::sidebar::ExampleDialog {
        collection_id: open.collection_id.clone(),
        request_id: open.request_id.clone(),
        index: Some(open.index),
        name: open.example.name.clone(),
        description: open.example.description.clone(),
    });
}

/// The example Try acts on, cloned out of state: the open dialog's
/// when it is up, else the active example tab's.
fn example_source(state: &AppState) -> Option<(String, crate::domain::collection::RequestExample)> {
    let (collection_id, request_id, index) = match &state.example_dialog {
        Some(dialog) => (
            dialog.collection_id.clone(),
            dialog.request_id.clone(),
            dialog.index?,
        ),
        None => {
            let open = state.tabs.active_tab().example.as_ref()?;
            (
                open.collection_id.clone(),
                open.request_id.clone(),
                open.index,
            )
        }
    };
    let example = state
        .requests
        .get(&collection_id)?
        .iter()
        .find(|r| r.id == request_id)?
        .examples
        .get(index)?
        .clone();
    Some((collection_id, example))
}

fn confirm_example(state: &mut AppState) {
    let Some(dialog) = state.example_dialog.take() else {
        return;
    };
    let name = dialog.name.trim().to_owned();
    if name.is_empty() {
        state.example_dialog = Some(dialog);
        return;
    }
    match dialog.index {
        Some(index) => {
            if let Some(example) = state
                .requests
                .get_mut(&dialog.collection_id)
                .and_then(|requests| requests.iter_mut().find(|r| r.id == dialog.request_id))
                .and_then(|request| request.examples.get_mut(index))
            {
                example.name = name;
                example.description.clone_from(&dialog.description);
            }
            sync_tab_examples(state, &dialog);
            crate::app::boot::persist_workspace_folders(state);
            state.status_message = Some("Example renamed".to_owned());
        }
        None => {
            let Some(mut example) = example_from_tab(state, name) else {
                return;
            };
            example.description.clone_from(&dialog.description);
            if let Some(request) = state
                .requests
                .get_mut(&dialog.collection_id)
                .and_then(|requests| requests.iter_mut().find(|r| r.id == dialog.request_id))
            {
                request.examples.push(example);
            }
            sync_tab_examples(state, &dialog);
            crate::app::boot::persist_workspace_folders(state);
            state.status_message = Some("Example saved".to_owned());
        }
    }
}

fn delete_example(state: &mut AppState) {
    let Some(dialog) = state.example_dialog.take() else {
        return;
    };
    if let Some(index) = dialog.index
        && let Some(request) = state
            .requests
            .get_mut(&dialog.collection_id)
            .and_then(|requests| requests.iter_mut().find(|r| r.id == dialog.request_id))
        && index < request.examples.len()
    {
        request.examples.remove(index);
        // The deleted example's tab closes; later examples shift down
        // one place and their tabs follow.
        let mut close = Vec::new();
        for tab in &mut state.tabs.tabs {
            if let Some(open) = &mut tab.example
                && open.collection_id == dialog.collection_id
                && open.request_id == dialog.request_id
            {
                if open.index == index {
                    close.push(tab.id.clone());
                } else if open.index > index {
                    open.index -= 1;
                }
            }
        }
        for id in close {
            state.tabs.close(&id);
        }
    }
    sync_tab_examples(state, &dialog);
    crate::app::boot::persist_workspace_folders(state);
    state.status_message = Some("Example deleted".to_owned());
}

/// Bruno's Try: the example's request in a transient tab that is not
/// saved anywhere and changes neither the request nor the example.
fn try_example(state: &mut AppState) {
    let Some((collection_id, example)) = example_source(state) else {
        return;
    };
    state.example_dialog = None;
    let mut request =
        crate::domain::collection::SavedRequest::new_in(collection_id, example.name.clone());
    request.method = example.request.method.clone();
    request.url.clone_from(&example.request.url);
    request.headers.clone_from(&example.request.headers);
    request.params.clone_from(&example.request.params);
    request.body_type = example.request.body_type.clone();
    request.body.clone_from(&example.request.body);
    let mut tab = RequestTabState::from_saved(&request);
    tab.saved_as = None;
    tab.modified = false;
    state.tabs.tabs.push(tab);
    state.tabs.active = state.tabs.tabs.len() - 1;
}

fn sync_tab_examples(state: &mut AppState, dialog: &crate::state::sidebar::ExampleDialog) {
    let examples = state
        .requests
        .get(&dialog.collection_id)
        .and_then(|requests| requests.iter().find(|r| r.id == dialog.request_id))
        .map_or_default(|request| request.examples.clone());
    for tab in &mut state.tabs.tabs {
        if tab.saved_as.as_ref() == Some(&(dialog.collection_id.clone(), dialog.request_id.clone()))
        {
            tab.examples.clone_from(&examples);
        }
        // An open example tab of this request takes the fresh copy:
        // a rename retitles it, a changed response rebuilds its viewer.
        let fresh = tab.example.as_ref().and_then(|open| {
            (open.collection_id == dialog.collection_id && open.request_id == dialog.request_id)
                .then(|| examples.get(open.index).cloned())
                .flatten()
        });
        if let Some(fresh) = fresh {
            tab.title.clone_from(&fresh.name);
            let response_changed = match &mut tab.example {
                Some(open) => open.refresh(fresh.clone()),
                None => false,
            };
            if response_changed {
                let (display, is_json) = crate::state::tabs::example_display(&fresh);
                tab.set_viewer_content(display, is_json);
            }
        }
    }
}

/// The active tab's request and response as one example, as Bruno
/// captures them.
fn example_from_tab(
    state: &AppState,
    name: String,
) -> Option<crate::domain::collection::RequestExample> {
    use crate::domain::collection::{ExampleRequest, ExampleResponse, RequestExample};
    use crate::domain::request::{BodyType, KeyValue};
    let tab = state.tabs.active_tab();
    let response = tab.response.as_ref().filter(|r| r.error.is_none())?;
    let mut headers: Vec<KeyValue> = response
        .headers
        .iter()
        .map(|(key, value)| KeyValue {
            id: uuid::Uuid::new_v4().to_string(),
            key: key.clone(),
            value: value.clone(),
            enabled: true,
        })
        .collect();
    headers.sort_by(|a, b| a.key.cmp(&b.key));
    let content_type = response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-type"))
        .map_or_default(|(_, value)| value.to_ascii_lowercase());
    let body_type = if content_type.contains("json") {
        "json"
    } else if content_type.contains("xml") {
        "xml"
    } else if content_type.contains("html") {
        "html"
    } else {
        "text"
    };
    Some(RequestExample {
        name,
        description: String::new(),
        request: ExampleRequest {
            method: tab.method.clone(),
            url: tab.url.clone(),
            headers: tab.headers.clone(),
            params: tab.params.clone(),
            body_type: tab.body_type.clone(),
            body: if tab.body_type == BodyType::None {
                String::new()
            } else {
                tab.body_editor.content()
            },
        },
        response: ExampleResponse {
            status: response.status,
            status_text: response.status_text.clone(),
            headers,
            body_type: body_type.to_owned(),
            body: response.body.clone(),
        },
    })
}
