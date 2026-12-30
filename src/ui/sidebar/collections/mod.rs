//! The collections tree: header with the "New" menu, then one row per
//! visible collection, folder and request.

mod cache;
mod drag_row;
mod menu;
pub mod model;
mod row;

pub use cache::TreeCache;
pub use row::METHOD_COLUMN;

use std::ops::Range;

use iced::widget::{Space, column, container, responsive, row as hrow, text};
use iced::{Alignment, Element, Length, Padding};

use crate::i18n::t;

use crate::app::AppState;
use crate::message::{AppMsg, ImportMsg, MenuId, Message, SidebarMsg};
use crate::ui::components::button::{self, Size, Variant, button_with_icon};
use crate::ui::components::{
    hairline,
    menu::{self as menus, Align},
    scroll,
};
use crate::ui::icons;
use crate::ui::theme::{
    HAIRLINE, ICON_SM, LINE_MD, LINE_SM, ROW_HEIGHT, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS,
    TAB_STRIP_HEIGHT, TEXT_LG, TEXT_MD, TEXT_SM, Tokens, UI_FONT_MEDIUM, line,
};

use row::{Context, Drag};

/// Widget id of the collections tree scrollable, so scroll position is
/// restored when switching back from another sidebar panel.
pub const COLLECTIONS_TREE_ID: &str = "sidebar-collections-tree";

pub fn view(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let body: Element<'_, Message> = if state.collections.is_empty() {
        empty_state(t)
    } else {
        tree(state, t)
    };
    super::undo::layer(
        state,
        column![header(state, t), hairline(t), body]
            .height(Length::Fill)
            .into(),
    )
}

fn header<'a>(state: &AppState, t: &'static Tokens) -> Element<'a, Message> {
    let open = state.chrome.open_menu == Some(MenuId::SidebarNew);
    let label = hrow![
        text(t!("sidebar.action.new").to_string())
            .size(TEXT_SM)
            .font(UI_FONT_MEDIUM),
        icons::chevron_down().size(ICON_SM).color(t.text_muted),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    let trigger = iced::widget::button(container(label).center_y(Length::Fill))
        .on_press(Message::App(AppMsg::MenuToggled(MenuId::SidebarNew)))
        .height(Size::Regular.height())
        .padding(Padding {
            left: SPACE_LG + HAIRLINE,
            right: SPACE_MD + HAIRLINE,
            ..Padding::ZERO
        })
        .style(move |_, status| {
            let status = if open {
                iced::widget::button::Status::Pressed
            } else {
                status
            };
            button::style(t, Variant::Secondary, status)
        });
    let panel = open.then(|| menu::new_menu(state, t));
    let new = menus::popover(
        trigger,
        panel,
        Align::Start,
        Message::App(AppMsg::MenuDismissed),
    );
    container(
        hrow![
            text(t!("sidebar.collections").to_string())
                .size(TEXT_LG)
                .font(UI_FONT_MEDIUM)
                .color(t.text)
                .wrapping(iced_core::text::Wrapping::None),
            Space::new().width(Length::Fill),
            new,
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .height(TAB_STRIP_HEIGHT - HAIRLINE)
    .padding(Padding {
        left: SPACE_LG,
        right: SPACE_MD,
        ..Padding::ZERO
    })
    .align_y(Alignment::Center)
    .into()
}

/// Rows per block. The tree is a column of blocks: those near the viewport
/// hold their rows, the rest are spacers just as tall, so the scroll extent
/// stays exact and every row keeps its child slot while its block is built.
const BLOCK: usize = 16;
/// Rows built past either edge of the viewport.
const OVERSCAN: f32 = 8.0;

fn tree<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    responsive(move |size| blocks(state, t, size.height)).into()
}

fn blocks<'a>(state: &'a AppState, t: &'static Tokens, viewport: f32) -> Element<'a, Message> {
    let mut cache = state.sidebar.tree_cache.borrow_mut();
    let lines = cache.sync(state);
    let cx = Context {
        t,
        selected: selected_request(state),
        renaming: state.sidebar.renaming.as_ref(),
        menu: state.sidebar.context_menu.as_deref(),
        drag: state
            .sidebar
            .drag
            .as_ref()
            .and_then(|d| Drag::find(d, lines)),
        app_state: Some(state),
    };
    // A row being renamed, showing its menu or pressed keeps its widgets
    // even scrolled away: they hold the focused field and the gesture.
    let keep = |id: &str| {
        cx.renaming.is_some_and(|r| r.target.id() == id)
            || cx.menu == Some(id)
            || state.sidebar.drag.as_ref().is_some_and(|d| d.item == id)
    };
    let kept: Vec<usize> = (0..lines.len())
        .filter(|&i| keep(&lines[i].row.id))
        .map(|i| i / BLOCK)
        .collect();
    let near = blocks_near(state.sidebar.tree_scroll, viewport, lines.len());
    let built = lines
        .chunks(BLOCK)
        .enumerate()
        .map(|(b, chunk)| -> Element<'a, Message> {
            if near.contains(&b) || kept.contains(&b) {
                column(
                    (b * BLOCK..)
                        .zip(chunk)
                        .map(|(i, line)| row::view(&cx, i, line)),
                )
                .into()
            } else {
                Space::new().height(chunk.len() as f32 * ROW_HEIGHT).into()
            }
        });
    scroll::vertical(t, column(built).padding([SPACE_XS, 0.0]))
        .id(COLLECTIONS_TREE_ID)
        .on_scroll(|v| Message::Sidebar(SidebarMsg::TreeScrolled(v.absolute_offset().y)))
        .height(Length::Fill)
        .into()
}

/// The blocks of a `rows`-row tree scrolled to `scroll` in a `viewport`-tall
/// area that are on screen or within [`OVERSCAN`] rows of it.
fn blocks_near(scroll: f32, viewport: f32, rows: usize) -> Range<usize> {
    let content = rows as f32 * ROW_HEIGHT + 2.0 * SPACE_XS;
    let top = scroll.min(content - viewport).max(0.0) - SPACE_XS;
    let first = (top / ROW_HEIGHT - OVERSCAN).max(0.0) as usize;
    let last = (((top + viewport) / ROW_HEIGHT).ceil() + OVERSCAN).max(0.0) as usize;
    first / BLOCK..last.min(rows).div_ceil(BLOCK)
}

/// The row open in the active tab: the tree highlights where you are.
/// An example tab highlights its example row, as Bruno does.
fn selected_request(state: &AppState) -> Option<String> {
    let tab = state.tabs.active_tab();
    if let Some(example) = &tab.example {
        return Some(format!("example:{}:{}", example.request_id, example.index));
    }
    tab.saved_as.as_ref().map(|(_, id)| id.clone())
}

fn empty_state(t: &'static Tokens) -> Element<'static, Message> {
    let create = button_with_icon(
        t,
        icons::folder_plus(),
        t!("sidebar.collections.create").to_string(),
        Variant::Secondary,
        Size::Regular,
    )
    .on_press(Message::Sidebar(SidebarMsg::CreateCollectionOpened));
    let import = button_with_icon(
        t,
        icons::import(),
        t!("sidebar.action.import").to_string(),
        Variant::Ghost,
        Size::Regular,
    )
    .on_press(Message::Import(ImportMsg::ImportCollectionFile));
    container(
        column![
            text(t!("sidebar.collections.empty_title").to_string())
                .size(TEXT_MD)
                .line_height(line(LINE_MD))
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            text(t!("sidebar.collections.empty_body").to_string())
                .size(TEXT_SM)
                .line_height(line(LINE_SM))
                .color(t.text_muted),
            Space::new().height(SPACE_XS),
            hrow![create, import].spacing(SPACE_MD),
        ]
        .spacing(SPACE_XS),
    )
    .padding([SPACE_XL, SPACE_LG])
    .into()
}

#[cfg(test)]
mod tests {
    use iced::advanced::renderer::Headless;
    use iced::advanced::widget::{Id, Operation, operation};
    use iced::{Pixels, Rectangle, Vector};
    use iced_runtime::user_interface::{Cache, UserInterface};

    use super::*;
    use crate::domain::collection::{Collection, SavedRequest};
    use crate::state::sidebar::{Rename, RenameTarget, rename_input_id};
    use crate::test_support::TempDir;

    const REQUESTS: usize = 2_000;

    /// What a frame of the window holds: every text, the text inputs' ids,
    /// and the content height of each scrollable.
    #[derive(Default)]
    struct Frame {
        texts: Vec<String>,
        bounds: Vec<(String, Rectangle)>,
        inputs: Vec<Id>,
        extents: Vec<f32>,
    }

    impl Operation for Frame {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }

        fn text(&mut self, _id: Option<&Id>, bounds: Rectangle, text: &str) {
            self.texts.push(text.to_owned());
            self.bounds.push((text.to_owned(), bounds));
        }

        fn text_input(
            &mut self,
            id: Option<&Id>,
            _bounds: Rectangle,
            _state: &mut dyn operation::TextInput,
        ) {
            self.inputs.extend(id.cloned());
        }

        fn scrollable(
            &mut self,
            _id: Option<&Id>,
            _bounds: Rectangle,
            content: Rectangle,
            _translation: Vector,
            _state: &mut dyn operation::Scrollable,
        ) {
            self.extents.push(content.height);
        }
    }

    fn frame(state: &AppState) -> Frame {
        let mut renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::ui::theme::UI_FONT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");
        let mut ui = UserInterface::build(
            crate::ui::layout::view(state),
            iced::Size::new(1280.0, 800.0),
            Cache::default(),
            &mut renderer,
        );
        let mut frame = Frame::default();
        ui.operate(&renderer, &mut frame);
        frame
    }

    fn requests_shown(frame: &Frame) -> Vec<&str> {
        frame
            .texts
            .iter()
            .map(String::as_str)
            .filter(|t| t.starts_with("Request "))
            .collect()
    }

    fn big_tree(dir: &TempDir) -> AppState {
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.collections = vec![Collection {
            id: "c".into(),
            name: "C".into(),
            created_at: 0,
            source: None,
            variables: Default::default(),
            variable_descriptions: Default::default(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        }];
        let requests = (0..REQUESTS).map(|i| {
            SavedRequest::new_in_group(
                "c".into(),
                None,
                format!("Request {i}"),
                i64::try_from(i).unwrap_or(i64::MAX),
            )
        });
        state.requests.insert("c".into(), requests.collect());
        state.sidebar.expanded.insert("c".into());
        state
    }

    #[test]
    fn only_rows_near_the_viewport_are_built() {
        let dir = TempDir::new("tree-window");
        let mut state = big_tree(&dir);
        // The collection, its requests, then the Scenarios group
        // heading and its guiding empty row.
        let rows = REQUESTS + 3;
        let extent = rows as f32 * ROW_HEIGHT + 2.0 * SPACE_XS;

        let top = frame(&state);
        let shown = requests_shown(&top);
        assert!(shown.contains(&"Request 0"));
        assert!(shown.len() < 100, "{} rows built", shown.len());
        assert!(
            top.extents.contains(&extent),
            "the tree scrolls as far as all {rows} rows"
        );

        state.sidebar.tree_scroll = 1_000.0 * ROW_HEIGHT;
        let middle = frame(&state);
        let shown = requests_shown(&middle);
        assert!(
            shown.contains(&"Request 1000") && !shown.contains(&"Request 0"),
            "{shown:?}"
        );
        assert!(shown.len() < 100);
        assert!(middle.extents.contains(&extent));
    }

    /// The rename field stays in the tree, focused, while its row is
    /// scrolled away.
    #[test]
    fn a_row_being_renamed_is_built_wherever_the_tree_is_scrolled() {
        let dir = TempDir::new("tree-rename");
        let mut state = big_tree(&dir);
        let last = state.requests["c"][REQUESTS - 1].id.clone();
        state.sidebar.renaming = Some(Rename {
            target: RenameTarget::Request {
                id: last,
                collection_id: "c".into(),
            },
            original: format!("Request {}", REQUESTS - 1),
        });
        assert!(frame(&state).inputs.contains(&rename_input_id()));
    }

    /// At (and below) the minimum width the header fits whole, there is
    /// no Chain button, and a collection name is not cut.
    #[test]
    fn the_header_fits_at_the_minimum_sidebar_width() {
        let dir = TempDir::new("header-min-width");
        let mut state = big_tree(&dir);
        state.collections[0].name = "Demo Plan".into();
        state.sidebar_width = 160.0;
        let frame = frame(&state);
        assert!(
            !frame.texts.iter().any(|t| t == "Chain"),
            "{:?}",
            frame.texts
        );
        assert!(
            frame.texts.iter().any(|t| t == "Demo Plan"),
            "{:?}",
            frame.texts
        );
        let edge = crate::ui::theme::RAIL_WIDTH + crate::state::session::MIN_SIDEBAR_WIDTH;
        for name in ["Collections", "New"] {
            let (_, bounds) = frame
                .bounds
                .iter()
                .find(|(t, _)| t == name)
                .unwrap_or_else(|| panic!("{name} missing: {:?}", frame.texts));
            assert!(
                bounds.x + bounds.width <= edge + 0.5,
                "{name} ends at {} past sidebar edge {edge}",
                bounds.x + bounds.width
            );
        }
    }

    /// The Scenarios group sits in the tree under the collection's
    /// requests: heading always, one row per scenario file, and the
    /// guiding create row while there are none.
    #[test]
    fn the_scenarios_group_lists_scenario_files_and_guides_when_empty() {
        let dir = TempDir::new("tree-scenarios");
        let root = dir.path().join("booking-api");
        std::fs::create_dir_all(&root).unwrap();
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.collections = vec![Collection {
            id: "c".into(),
            name: "Booking API".into(),
            created_at: 0,
            source: None,
            variables: Default::default(),
            variable_descriptions: Default::default(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        }];
        state.folder_collections.insert("c".into(), root.clone());
        state.sidebar.expanded.insert("c".into());

        let empty = frame(&state);
        assert!(
            empty.texts.iter().any(|t| t == "Scenarios"),
            "{:?}",
            empty.texts
        );
        assert!(
            empty.texts.iter().any(|t| t == "Create scenario"),
            "empty group guides to the first scenario: {:?}",
            empty.texts
        );

        nyawit_store::scenario_files::create_scenario(&root, "Register Booking").unwrap();
        // A fresh tree generation, as the create message would bump.
        state
            .tree_generation
            .set(state.tree_generation.get().wrapping_add(1));
        let listed = frame(&state);
        assert!(
            listed.texts.iter().any(|t| t == "Register Booking"),
            "{:?}",
            listed.texts
        );
        assert!(
            !listed.texts.iter().any(|t| t == "Create scenario"),
            "the guiding row leaves once a scenario exists: {:?}",
            listed.texts
        );
    }

    #[test]
    fn the_built_blocks_follow_the_scroll() {
        let viewport = 20.0 * ROW_HEIGHT;
        assert_eq!(blocks_near(0.0, viewport, 5), 0..1);
        assert_eq!(blocks_near(0.0, viewport, 2_000), 0..2);
        assert_eq!(blocks_near(1_000.0 * ROW_HEIGHT, viewport, 2_000), 61..65);
        assert_eq!(
            blocks_near(1.0e9, viewport, 2_000),
            123..125,
            "an offset past the end shows the end"
        );
        assert_eq!(blocks_near(0.0, f32::INFINITY, 2_000), 0..125);
    }

    #[test]
    fn the_collections_new_menu_hosts_collection_folders_and_actions() {
        let dir = TempDir::new("collections-new-menu");
        let folder = dir.path().join("servertest");
        nyawit_store::collection_folder::create(&folder, "Servertest").unwrap();

        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state
            .collection_folders
            .open(&folder, "Servertest")
            .unwrap();

        let mut renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::ui::theme::UI_FONT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");
        let mut ui = UserInterface::build(
            menu::new_menu(&state, state.tokens()),
            iced::Size::new(1280.0, 800.0),
            Cache::default(),
            &mut renderer,
        );
        let mut f = Frame::default();
        ui.operate(&renderer, &mut f);
        assert!(
            f.texts.iter().any(|t| t == "COLLECTION FOLDERS"),
            "{:?}",
            f.texts
        );
        assert!(f.texts.iter().any(|t| t == "Servertest"), "{:?}", f.texts);
        assert!(
            f.texts.iter().any(|t| t == "Open collection folder…"),
            "{:?}",
            f.texts
        );
        assert!(
            f.texts
                .iter()
                .any(|t| t == "Convert active collection to folder…"),
            "{:?}",
            f.texts
        );
    }
}
