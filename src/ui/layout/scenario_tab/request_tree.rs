//! Collapsible nested folder tree matching the Collections sidebar.
//!
//! Uses the exact same visual tokens and `seq` display order as
//! `ui::sidebar::collections`:
//! - Preserves folder and request order (`Vec`, never re-sorting alphabetically)
//! - Full uppercase HTTP method labels (`GET`, `POST`, `PUT`, `PATCH`, `DELETE`, ...)
//!   using `*ui::sidebar::collections::METHOD_COLUMN`, `MONO`, `TEXT_CAPTION`
//! - `icons::folder_for_name` (so `Auth` shows the lock icon, `Helper` shows `<>`, etc.)
//! - `ICON_LG` disclosure box, `INDENT = ICON_LG + SPACE_XS`, `TEXT_MD` row labels
//! - Used by both Flows picker and Load Test checklist inside `scroll::both`.

use std::collections::HashSet;

use iced::widget::{Space, button, checkbox, column, container, row, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use crate::i18n::t;
use crate::message::Message;
use crate::state::scenario::ScenarioRequestChoice;
use crate::ui::icons;
use crate::ui::sidebar::collections::METHOD_COLUMN;
use crate::ui::theme::{
    ICON_LG, ICON_SM, MONO, RADIUS_SM, SPACE_MD, SPACE_XS, TEXT_CAPTION, TEXT_MD, Tokens,
    UI_FONT_MEDIUM,
};

use super::soft;

const DISCLOSURE: f32 = ICON_LG;
const INDENT_STEP: f32 = DISCLOSURE + SPACE_XS;
const ICON_BOX: f32 = ICON_SM + SPACE_XS;
const ROW_HEIGHT_EST: f32 = 28.0;
const MAX_SEARCH_LEAVES: usize = 200;

#[derive(Default)]
struct FolderNode<'a> {
    /// Ordered child folders matching the Collections sidebar (`seq`, then name).
    subfolders: Vec<(String, FolderNode<'a>)>,
    requests: Vec<&'a ScenarioRequestChoice>,
}

impl<'a> FolderNode<'a> {
    fn subfolder_mut(&mut self, name: &str) -> &mut FolderNode<'a> {
        if let Some(pos) = self.subfolders.iter().position(|(n, _)| n == name) {
            return &mut self.subfolders[pos].1;
        }
        self.subfolders.push((name.to_owned(), FolderNode::default()));
        &mut self.subfolders.last_mut().expect("pushed").1
    }
}

fn build_tree<'a>(choices: &[&'a ScenarioRequestChoice]) -> FolderNode<'a> {
    let mut root = FolderNode::default();
    for &choice in choices {
        // Strip the exact `choice.name` suffix so slashes inside a request name
        // (e.g. `arrival-detail/{TripId}`) never turn into fake subfolders!
        let folder_prefix = choice
            .path
            .strip_suffix(&choice.name)
            .map(|p| p.trim_end_matches('/'))
            .unwrap_or_else(|| choice.path.rsplit_once('/').map_or("", |(p, _)| p));
        let mut cur = &mut root;
        if !folder_prefix.is_empty() {
            for seg in folder_prefix.split('/').filter(|s| !s.is_empty()) {
                cur = cur.subfolder_mut(seg);
            }
        }
        cur.requests.push(choice);
    }
    root
}

pub(super) struct TreeConfig<'b> {
    pub expanded: &'b HashSet<String>,
    pub searching: bool,
    pub show_url: bool,
    /// When `Some`, renders a checkbox before each request row (Load Test).
    pub selected_paths: Option<&'b [&'b str]>,
    pub on_toggle_folder: fn(String) -> Message,
    pub on_click_request: fn(String) -> Message,
    pub on_toggle_checkbox: Option<fn(String) -> Message>,
}

/// Renders the tree and returns `(element, visible_row_count)`.
pub(super) fn view<'a>(
    t: &'static Tokens,
    choices: &[&'a ScenarioRequestChoice],
    cfg: &TreeConfig<'_>,
) -> (Element<'a, Message>, usize) {
    let tree = build_tree(choices);
    let mut items: Vec<Element<'a, Message>> = Vec::new();
    let mut rows = 0usize;
    let mut leaves_shown = 0usize;

    render_node(
        t,
        &tree,
        "",
        0,
        cfg,
        &mut items,
        &mut rows,
        &mut leaves_shown,
    );

    if cfg.searching && choices.len() > MAX_SEARCH_LEAVES {
        items.push(
            container(
                text(
                    t!(
                        "scenario.narrow_search",
                        shown = MAX_SEARCH_LEAVES,
                        total = choices.len()
                    )
                    .into_owned(),
                )
                .size(TEXT_CAPTION)
                .color(t.text_subtle)
                .wrapping(text::Wrapping::None),
            )
            .padding(Padding {
                top: SPACE_XS,
                right: SPACE_MD,
                bottom: SPACE_XS,
                left: 8.0,
            })
            .into(),
        );
        rows += 1;
    }

    (column(items).spacing(1).into(), rows)
}

pub(super) fn estimated_height(rows: usize, min_h: f32, max_h: f32) -> f32 {
    (rows as f32 * ROW_HEIGHT_EST + 8.0).clamp(min_h, max_h)
}

#[allow(clippy::too_many_arguments)]
fn render_node<'a>(
    t: &'static Tokens,
    node: &FolderNode<'a>,
    prefix: &str,
    depth: usize,
    cfg: &TreeConfig<'_>,
    out: &mut Vec<Element<'a, Message>>,
    rows: &mut usize,
    leaves_shown: &mut usize,
) {
    for (folder_name, child) in &node.subfolders {
        if cfg.searching && *leaves_shown >= MAX_SEARCH_LEAVES {
            break;
        }
        let key = if prefix.is_empty() {
            folder_name.clone()
        } else {
            format!("{prefix}/{folder_name}")
        };
        let is_expanded = cfg.searching || cfg.expanded.contains(&key);
        let chevron = if is_expanded {
            icons::chevron_down()
        } else {
            icons::chevron_right()
        };
        let folder_icon = icons::folder_for_name(folder_name, is_expanded);
        let left_pad = SPACE_XS + depth as f32 * INDENT_STEP;
        let toggle_key = key.clone();
        let on_toggle = cfg.on_toggle_folder;

        let folder_row = button(
            row![
                container(chevron.size(ICON_SM).color(t.text_muted))
                    .width(Length::Fixed(DISCLOSURE))
                    .height(Length::Fixed(DISCLOSURE))
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center),
                container(folder_icon.size(ICON_SM).color(t.text_muted))
                    .width(Length::Fixed(ICON_BOX))
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Center),
                Space::new().width(Length::Fixed(INDENT_STEP - DISCLOSURE)),
                text(folder_name.clone())
                    .size(TEXT_MD)
                    .font(if depth == 0 {
                        UI_FONT_MEDIUM
                    } else {
                        crate::ui::theme::UI_FONT
                    })
                    .color(t.text)
                    .wrapping(text::Wrapping::None),
            ]
            .align_y(Alignment::Center),
        )
        .padding(Padding {
            top: 3.0,
            right: SPACE_MD,
            bottom: 3.0,
            left: left_pad,
        })
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    t.hover
                } else {
                    Color::TRANSPARENT
                },
            )),
            text_color: t.text,
            border: Border {
                radius: RADIUS_SM.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .on_press(on_toggle(toggle_key));

        out.push(folder_row.into());
        *rows += 1;

        if is_expanded {
            render_node(t, child, &key, depth + 1, cfg, out, rows, leaves_shown);
        }
    }

    for &choice in &node.requests {
        if cfg.searching && *leaves_shown >= MAX_SEARCH_LEAVES {
            break;
        }
        *leaves_shown += 1;
        *rows += 1;

        let checked = cfg
            .selected_paths
            .is_some_and(|sel| sel.contains(&choice.path.as_str()));
        let method_upper = choice.method.trim().to_ascii_uppercase();
        let method_label = if method_upper.is_empty() {
            "REQ".to_owned()
        } else {
            method_upper.clone()
        };
        let method_color = if method_upper.is_empty() {
            t.text_subtle
        } else {
            t.method_color(&method_upper)
        };
        let left_pad = SPACE_XS + depth as f32 * INDENT_STEP;

        let mut content = row![].align_y(Alignment::Center);
        if let Some(on_check) = cfg.on_toggle_checkbox {
            let toggle_path = choice.path.clone();
            content = content.push(
                checkbox(checked)
                    .on_toggle(move |_| on_check(toggle_path.clone()))
                    .size(14.0),
            );
            content = content.push(Space::new().width(Length::Fixed(6.0)));
        }
        content = content.push(
            text(method_label)
                .size(TEXT_CAPTION)
                .font(MONO)
                .color(method_color)
                .width(*METHOD_COLUMN)
                .wrapping(text::Wrapping::None),
        );
        content = content.push(
            text(choice.name.clone())
                .size(TEXT_MD)
                .color(if cfg.selected_paths.is_some() && !checked {
                    t.text_muted
                } else {
                    t.text
                })
                .wrapping(text::Wrapping::None),
        );
        if cfg.show_url && !choice.url.trim().is_empty() {
            content = content.push(Space::new().width(Length::Fixed(SPACE_MD)));
            content = content.push(
                text(choice.url.clone())
                    .size(TEXT_CAPTION)
                    .font(MONO)
                    .color(t.text_subtle)
                    .wrapping(text::Wrapping::None),
            );
        }

        let click_path = choice.path.clone();
        let on_click = cfg.on_click_request;
        let req_row = button(content)
            .padding(Padding {
                top: 3.0,
                right: SPACE_MD,
                bottom: 3.0,
                left: left_pad,
            })
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if checked {
                    soft(t.accent, 0.1)
                } else if matches!(status, button::Status::Hovered) {
                    t.hover
                } else {
                    Color::TRANSPARENT
                })),
                text_color: t.text,
                border: Border {
                    radius: RADIUS_SM.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .on_press(on_click(click_path));

        out.push(req_row.into());
    }
}
