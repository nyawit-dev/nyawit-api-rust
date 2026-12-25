//! Dropdown menus. [`popover`] anchors a floating panel under any trigger;
//! [`panel`] builds the standard menu panel (32 px rows, icon, label,
//! shortcut). The app owns which menu is open, so a menu is just state
//! plus two messages: toggle on the trigger, dismiss from the popover.

use iced::advanced::widget::{Operation, Tree};
use iced::advanced::renderer::Renderer as _;
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::widget::{Space, Text, button, column, container, row, text};
use iced::{
    Alignment, Background, Border, Color, Element, Event, Font, Length, Padding, Point, Rectangle,
    Shadow, Size, Vector, keyboard,
};

use crate::ui::theme::{
    CONTROL_LG, CONTROL_SM, ICON_MD, RADIUS_LG, RADIUS_SM, SPACE_MD, SPACE_XS, TEXT_CAPTION,
    TEXT_MD, TEXT_SM, Tokens, UI_FONT_MEDIUM,
};

/// Size of an inline trailing action button inside a menu row.
pub const ROW_ACTION: f32 = 28.0;

/// Gap between the trigger and the panel.
const GAP: f32 = SPACE_XS;

/// Closest a panel may come to a window edge. A long panel capped at
/// exactly the room below its trigger ended flush with (or, with the
/// frame padding, past) the window's bottom edge: its border, shadow
/// and pinned footer were clipped there and the footer strip read as
/// a dim black band. Reserving this margin keeps the whole panel,
/// footer included, inside the window.
const EDGE_MARGIN: f32 = SPACE_MD;

/// Which edge of the trigger the panel lines up with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Start,
    End,
}

pub enum Entry<'a, M> {
    Item(Box<Item<'a, M>>),
    Separator,
    Section(String),
    Custom(Element<'a, M>),
}

pub struct Item<'a, M> {
    label: String,
    on_select: M,
    icon: Option<Text<'a>>,
    shortcut: Option<String>,
    checked: bool,
    color: Option<Color>,
    font: Option<Font>,
    lead: Option<Element<'a, M>>,
    dot: Option<Color>,
}

impl<'a, M> Item<'a, M> {
    pub fn new(label: impl Into<String>, on_select: M) -> Self {
        Item {
            label: crate::i18n::tr_owned(&label.into()),
            on_select,
            icon: None,
            shortcut: None,
            checked: false,
            color: None,
            font: None,
            lead: None,
            dot: None,
        }
    }

    /// A custom element before the label (a colored method name).
    pub fn lead(mut self, lead: impl Into<Element<'a, M>>) -> Self {
        self.lead = Some(lead.into());
        self
    }

    /// A status dot at the end of the row (unsaved changes).
    #[allow(dead_code)]
    pub fn dot(mut self, color: Option<Color>) -> Self {
        self.dot = color;
        self
    }

    pub fn icon(mut self, icon: Text<'a>) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn shortcut(mut self, keys: impl Into<String>) -> Self {
        self.shortcut = Some(keys.into());
        self
    }

    /// Marks the current choice with a check.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// Label color and font (method names are colored mono).
    pub fn styled(mut self, color: Color, font: Font) -> Self {
        self.color = Some(color);
        self.font = Some(font);
        self
    }
}

impl<'a, M> From<Item<'a, M>> for Entry<'a, M> {
    fn from(item: Item<'a, M>) -> Self {
        Entry::Item(Box::new(item))
    }
}

/// The standard menu panel.
pub fn panel<'a, M: Clone + 'a>(
    t: &'a Tokens,
    entries: Vec<Entry<'a, M>>,
    width: f32,
) -> Element<'a, M> {
    let (content, items, labels, checked) = entry_column(t, entries, 0);
    keyboard_menu(t, panel_frame(t, content, width), items, labels, checked)
}

/// Like [`panel`], but scrolls vertically within the popover's height cap.
pub fn scrollable_panel<'a, M: Clone + 'a>(
    t: &'a Tokens,
    entries: Vec<Entry<'a, M>>,
    width: f32,
) -> Element<'a, M> {
    let (content, items, labels, checked) = entry_column(t, entries, 0);
    let content = container(content)
        .width(Length::Fill)
        .style(move |_| raised_bg(t));
    keyboard_menu(
        t,
        panel_frame(
            t,
            crate::ui::components::scroll::vertical(t, content).into(),
            width,
        ),
        items,
        labels,
        checked,
    )
}

/// Like [`scrollable_panel`], but keeps `footer` entries pinned at the bottom
/// while `entries` scroll above them within the popover's height cap.
pub fn scrollable_panel_with_footer<'a, M: Clone + 'a>(
    t: &'a Tokens,
    entries: Vec<Entry<'a, M>>,
    footer: Vec<Entry<'a, M>>,
    width: f32,
) -> Element<'a, M> {
    let (body_content, mut items, mut labels, checked) = entry_column(t, entries, 0);
    // Fill the panel width explicitly: a shrink-wrapped scrolled
    // body left the strip beside it (under the floating scroller)
    // unpainted, which showed as a black band once the list was
    // scrolled far enough that the frame behind it was clipped.
    let body_content = container(body_content)
        .width(Length::Fill)
        .style(move |_| raised_bg(t));
    let body: Element<'a, M> = crate::ui::components::scroll::vertical(t, body_content).into();
    let (footer, footer_items, footer_labels, footer_checked) =
        entry_column(t, footer, items.len());
    let footer: Element<'a, M> = container(footer)
        .width(Length::Fill)
        .style(move |_| raised_bg(t))
        .into();
    items.extend(footer_items);
    labels.extend(footer_labels);
    keyboard_menu(
        t,
        panel_frame(
            t,
            Element::new(PinnedFooter {
                body,
                footer,
                fill: t.raised,
            }),
            width,
        ),
        items,
        labels,
        checked.or(footer_checked),
    )
}

/// Keyboard navigation for a menu panel: Up/Down move the highlight
/// (wrapping), Enter picks the highlighted item, Escape is the
/// popover's own dismiss. The highlight lives in the widget tree, so
/// it survives the panel being rebuilt every frame; it resets when a
/// different menu (different labels) takes the panel's place. The
/// checked item, when there is one, starts highlighted.
fn keyboard_menu<'a, M: Clone + 'a>(
    t: &'a Tokens,
    content: Element<'a, M>,
    items: Vec<M>,
    labels: Vec<String>,
    checked: Option<usize>,
) -> Element<'a, M> {
    let _ = t;
    Element::new(KeyboardMenu {
        content,
        items,
        labels,
        checked,
    })
}

thread_local! {
    /// The highlighted item index while a [`KeyboardMenu`] draws, read
    /// by its [`MenuRow`]s in the same synchronous draw pass.
    static MENU_HIGHLIGHT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// Where each selectable row landed in that draw, for scrolling
    /// the highlight into view on the next key press.
    static MENU_ROW_RECTS: std::cell::RefCell<Vec<(usize, Rectangle)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The next highlight for `key` among `count` items, wrapping at both
/// ends; `None` for a key that does not move it.
fn move_highlight(
    current: Option<usize>,
    count: usize,
    key: &keyboard::key::Named,
) -> Option<Option<usize>> {
    use keyboard::key::Named;
    if count == 0 {
        return None;
    }
    Some(match key {
        Named::ArrowDown => Some(current.map_or(0, |i| (i + 1) % count)),
        Named::ArrowUp => Some(current.map_or(count - 1, |i| (i + count - 1) % count)),
        Named::Home => Some(0),
        Named::End => Some(count - 1),
        _ => return None,
    })
}

struct KeyboardMenu<'a, M> {
    content: Element<'a, M>,
    items: Vec<M>,
    labels: Vec<String>,
    checked: Option<usize>,
}

#[derive(Default)]
struct KeyboardMenuState {
    labels: Vec<String>,
    highlight: Option<usize>,
    rects: std::cell::RefCell<Vec<(usize, Rectangle)>>,
}

impl<M: Clone> KeyboardMenu<'_, M> {
    fn sync(&self, state: &mut KeyboardMenuState) {
        if state.labels != self.labels {
            state.labels.clone_from(&self.labels);
            state.highlight = self.checked;
            state.rects.borrow_mut().clear();
        }
        if state.highlight.is_some_and(|i| i >= self.items.len()) {
            state.highlight = self.checked.filter(|i| *i < self.items.len());
        }
    }
}

impl<M: Clone> Widget<M, iced::Theme, iced::Renderer> for KeyboardMenu<'_, M> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<KeyboardMenuState>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(KeyboardMenuState::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<KeyboardMenuState>();
        self.sync(state);
        if let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event
            && modifiers.is_empty()
            && !crate::ui::settings::shortcuts::capture_active()
        {
            if let keyboard::Key::Named(named) = key
                && let Some(next) = move_highlight(state.highlight, self.items.len(), named)
            {
                state.highlight = next;
                shell.capture_event();
                shell.request_redraw();
                // Scroll the newly highlighted row into view: feed the
                // panel's scrollable the wheel turn a user would make.
                if let Some(index) = next
                    && let Some((_, rect)) = state
                        .rects
                        .borrow()
                        .iter()
                        .find(|(i, _)| *i == index)
                        .copied()
                {
                    let bounds = layout.bounds();
                    let need = if rect.y + rect.height > bounds.y + bounds.height {
                        rect.y + rect.height - (bounds.y + bounds.height)
                    } else if rect.y < bounds.y {
                        rect.y - bounds.y
                    } else {
                        0.0
                    };
                    if need != 0.0 {
                        let wheel = Event::Mouse(mouse::Event::WheelScrolled {
                            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -need },
                        });
                        let over = mouse::Cursor::Available(Point::new(
                            bounds.x + bounds.width / 2.0,
                            bounds.y + bounds.height / 2.0,
                        ));
                        self.content.as_widget_mut().update(
                            &mut tree.children[0],
                            &wheel,
                            layout,
                            over,
                            renderer,
                            clipboard,
                            shell,
                            viewport,
                        );
                    }
                }
                return;
            }
            if matches!(key, keyboard::Key::Named(keyboard::key::Named::Enter))
                && let Some(index) = state.highlight
                && let Some(item) = self.items.get(index)
            {
                shell.publish(item.clone());
                shell.capture_event();
                return;
            }
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        // Hovering a row moves the highlight with the pointer, so
        // Enter and the arrows continue from where the mouse is.
        if matches!(event, Event::Mouse(mouse::Event::CursorMoved { .. }))
            && let Some(point) = cursor.position()
        {
            let state = tree.state.downcast_mut::<KeyboardMenuState>();
            if let Some((index, _)) = state
                .rects
                .borrow()
                .iter()
                .find(|(_, rect)| rect.contains(point))
            {
                state.highlight = Some(*index);
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<KeyboardMenuState>();
        let highlight = if state.labels == self.labels {
            state.highlight
        } else {
            self.checked
        };
        MENU_HIGHLIGHT.with(|cell| cell.set(highlight));
        MENU_ROW_RECTS.with(|rects| rects.borrow_mut().clear());
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        MENU_HIGHLIGHT.with(|cell| cell.set(None));
        let rects = MENU_ROW_RECTS.with(|rects| std::mem::take(&mut *rects.borrow_mut()));
        if !rects.is_empty() {
            *state.rects.borrow_mut() = rects;
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

/// One selectable menu row: paints the keyboard highlight behind its
/// button and reports where it landed for scroll-into-view.
struct MenuRow<'a, M> {
    content: Element<'a, M>,
    index: Option<usize>,
    fill: Color,
    border: Color,
}

impl<M: Clone> Widget<M, iced::Theme, iced::Renderer> for MenuRow<'_, M> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if let Some(index) = self.index {
            MENU_ROW_RECTS.with(|rects| rects.borrow_mut().push((index, bounds)));
            if MENU_HIGHLIGHT.with(std::cell::Cell::get) == Some(index) {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds,
                        border: Border {
                            color: self.border,
                            width: 1.0,
                            radius: RADIUS_SM.into(),
                        },
                        ..Default::default()
                    },
                    Background::Color(self.fill),
                );
            }
        }
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

/// Lays out `footer` first so it always keeps its natural height, then gives
/// the remaining vertical space to `body` (shrinking tightly when `body` fits).
struct PinnedFooter<'a, M> {
    body: Element<'a, M>,
    footer: Element<'a, M>,
    /// The panel surface, painted across the footer's whole strip.
    fill: Color,
}

impl<M: Clone> Widget<M, iced::Theme, iced::Renderer> for PinnedFooter<'_, M> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.body), Tree::new(&self.footer)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.body, &self.footer]);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let max = limits.max();
        let footer_node =
            self.footer
                .as_widget_mut()
                .layout(&mut tree.children[1], renderer, limits);
        let footer_size = footer_node.size();
        let body_max_h = (max.height - footer_size.height).max(0.0);
        let body_limits = layout::Limits::new(Size::ZERO, Size::new(max.width, body_max_h));
        let body_node =
            self.body
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, &body_limits);
        let body_size = body_node.size();
        let width = body_size.width.max(footer_size.width);
        let height = body_size.height + footer_size.height;
        layout::Node::with_children(
            Size::new(width, height),
            vec![
                body_node,
                footer_node.move_to(Point::new(0.0, body_size.height)),
            ],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let mut children = layout.children();
        if let Some(body_layout) = children.next() {
            self.body.as_widget_mut().operate(
                &mut tree.children[0],
                body_layout,
                renderer,
                operation,
            );
        }
        if let Some(footer_layout) = children.next() {
            self.footer.as_widget_mut().operate(
                &mut tree.children[1],
                footer_layout,
                renderer,
                operation,
            );
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let mut children = layout.children();
        if let Some(body_layout) = children.next() {
            self.body.as_widget_mut().update(
                &mut tree.children[0],
                event,
                body_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
        if let Some(footer_layout) = children.next() {
            self.footer.as_widget_mut().update(
                &mut tree.children[1],
                event,
                footer_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let mut children = layout.children();
        let body_layout = children.next();
        let footer_layout = children.next();
        if let Some(footer_layout) = footer_layout
            && cursor.is_over(footer_layout.bounds())
        {
            return self.footer.as_widget().mouse_interaction(
                &tree.children[1],
                footer_layout,
                cursor,
                viewport,
                renderer,
            );
        }
        if let Some(body_layout) = body_layout {
            return self.body.as_widget().mouse_interaction(
                &tree.children[0],
                body_layout,
                cursor,
                viewport,
                renderer,
            );
        }
        mouse::Interaction::default()
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let mut children = layout.children();
        if let Some(body_layout) = children.next() {
            self.body.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                body_layout,
                cursor,
                viewport,
            );
        }
        if let Some(footer_layout) = children.next() {
            // The footer gets its own layer, created after the body's
            // scrollable layer: drawn in the base layer it sat under
            // that layer, and once the list had scrolled the footer
            // strip came out dim/black instead of the panel surface
            // (the environment menu's "Manage environments…" band).
            // Painting the strip first also covers any gap the footer
            // container itself leaves unpainted.
            let bounds = footer_layout.bounds();
            let fill = self.fill;
            renderer.with_layer(bounds, |renderer| {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds,
                        ..Default::default()
                    },
                    Background::Color(fill),
                );
                self.footer.as_widget().draw(
                    &tree.children[1],
                    renderer,
                    theme,
                    style,
                    footer_layout,
                    cursor,
                    viewport,
                );
            });
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        let mut children = layout.children();
        let body_layout = children.next()?;
        let footer_layout = children.next()?;
        let (first, rest) = tree.children.split_at_mut(1);
        let body = self.body.as_widget_mut().overlay(
            &mut first[0],
            body_layout,
            renderer,
            viewport,
            translation,
        );
        let footer = self.footer.as_widget_mut().overlay(
            &mut rest[0],
            footer_layout,
            renderer,
            viewport,
            translation,
        );
        match (body, footer) {
            (None, None) => None,
            (Some(only), None) | (None, Some(only)) => Some(only),
            (Some(b), Some(f)) => Some(overlay::Group::with_children(vec![b, f]).into()),
        }
    }
}

fn entry_column<'a, M: Clone + 'a>(
    t: &'a Tokens,
    entries: Vec<Entry<'a, M>>,
    first_index: usize,
) -> (Element<'a, M>, Vec<M>, Vec<String>, Option<usize>) {
    let mut items = Vec::new();
    let mut labels = Vec::new();
    let mut checked = None;
    let rows: Vec<Element<'a, M>> = entries
        .into_iter()
        .map(|entry| match entry {
            Entry::Item(item) => {
                let index = first_index + items.len();
                if item.checked && checked.is_none() {
                    checked = Some(index);
                }
                labels.push(item.label.clone());
                items.push(item.on_select.clone());
                Element::new(MenuRow {
                    content: item_view(t, *item),
                    index: Some(index),
                    fill: t.on_raised.hover,
                    border: t.accent_text,
                })
            }
            Entry::Separator => container(raised_hairline(t))
                .padding([SPACE_XS, 0.0])
                .into(),
            Entry::Section(title) => container(
                text(title)
                    .size(TEXT_CAPTION)
                    .font(UI_FONT_MEDIUM)
                    .color(t.on_raised.text_muted),
            )
            .padding(Padding {
                top: SPACE_XS,
                right: SPACE_MD,
                bottom: SPACE_XS,
                left: SPACE_MD,
            })
            .into(),
            Entry::Custom(element) => element,
        })
        .collect();
    (
        column(rows).width(Length::Fill).into(),
        items,
        labels,
        checked,
    )
}

/// The panel surface as a plain fill, painted by the scrolled content
/// itself so a long menu scrolled far never shows an unpainted
/// (black) strip where the frame behind it was clipped away.
fn raised_bg(t: &Tokens) -> container::Style {
    container::Style {
        background: Some(Background::Color(t.raised)),
        text_color: Some(t.text),
        ..Default::default()
    }
}

fn panel_frame<'a, M: 'a>(t: &'a Tokens, content: Element<'a, M>, width: f32) -> Element<'a, M> {
    // iced draws the border inside the padding; CSS draws it outside.
    container(content)
        .padding(SPACE_XS + crate::ui::theme::HAIRLINE)
        .width(width)
        .style(move |_| panel_style(t))
        .into()
}

fn item_view<'a, M: Clone + 'a>(t: &'a Tokens, item: Item<'a, M>) -> Element<'a, M> {
    let r = t.on_raised;
    let mut content = row![].spacing(SPACE_MD).align_y(Alignment::Center);
    if let Some(icon) = item.icon {
        let icon: Text<'a> = icon.size(TEXT_MD + 1.0).color(r.text_muted);
        // Hovering anywhere on the row pops its leading icon.
        content = content.push(crate::ui::components::animated_icon_row(icon, 300.0));
    }
    if let Some(lead) = item.lead {
        content = content.push(lead);
    }
    let mut label = text(item.label).size(TEXT_SM + 1.0);
    if let Some(color) = item.color {
        label = label.color(color);
    }
    if let Some(font) = item.font {
        label = label.font(font);
    }
    content = content.push(label).push(Space::new().width(Length::Fill));
    if let Some(keys) = item.shortcut {
        content = content.push(text(keys).size(TEXT_SM).color(r.text_muted));
    }
    if let Some(color) = item.dot {
        content = content.push(crate::ui::components::status_dot::dot(color));
    }
    if item.checked {
        let check: Text<'a> = crate::ui::icons::check().size(TEXT_SM).color(t.accent_text);
        content = content.push(check);
    }
    button(container(content).center_y(Length::Fill))
        .on_press(item.on_select)
        .width(Length::Fill)
        .height(CONTROL_LG)
        .padding(Padding::from([0.0, SPACE_MD]))
        .style(move |_, status| item_style(t, status))
        .into()
}

pub fn item_style(t: &Tokens, status: iced::widget::button::Status) -> iced::widget::button::Style {
    use iced::widget::button::Status;
    iced::widget::button::Style {
        background: matches!(status, Status::Hovered | Status::Pressed)
            .then_some(Background::Color(t.on_raised.hover)),
        text_color: t.text,
        border: Border {
            radius: RADIUS_SM.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A small icon button on the raised menu surface (rename, delete, forget).
pub fn row_action<'a, M: Clone + 'a>(
    t: &'a Tokens,
    icon: Text<'a>,
    label: String,
    on_press: M,
    danger: bool,
) -> Element<'a, M> {
    let btn = button(crate::ui::components::animated_icon(
        container(icon.size(ICON_MD))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    ))
    .on_press(on_press)
    .width(ROW_ACTION)
    .height(ROW_ACTION)
    .padding(0)
    .style(move |_, status| {
        use iced::widget::button::Status;
        let hovered = matches!(status, Status::Hovered | Status::Pressed);
        iced::widget::button::Style {
            background: hovered.then_some(Background::Color(t.on_raised.hover)),
            text_color: if danger && hovered {
                t.on_raised.status.error
            } else if hovered {
                t.text
            } else {
                t.on_raised.text_muted
            },
            border: Border {
                radius: RADIUS_SM.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    });
    crate::ui::components::tooltip::tooltip(t, btn, label, None)
}

fn raised_hairline<'a, M: 'a>(t: &'a Tokens) -> Element<'a, M> {
    container(
        Space::new()
            .width(Length::Fill)
            .height(crate::ui::theme::HAIRLINE),
    )
    .style(move |_| container::Style {
        background: Some(Background::Color(t.on_raised.border)),
        ..Default::default()
    })
    .into()
}

pub fn panel_style(t: &Tokens) -> container::Style {
    container::Style {
        background: Some(Background::Color(t.raised)),
        text_color: Some(t.text),
        border: Border {
            color: t.on_raised.border,
            width: 1.0,
            radius: RADIUS_LG.into(),
        },
        // No blurred shadow: the tiny-skia fallback renderer
        // draws a quad's shadow pixmap without the damage clip
        // mask, so every partial redraw darkens the panel
        // interior that was not repainted (the env-menu
        // footer and palette list turned black over time).
        // Elevation reads from the border and raised surface.
        shadow: Shadow::default(),
        ..Default::default()
    }
}

/// The compact trigger of an inline dropdown ("JSON ▾"): 24 px, label
/// then a muted chevron, a hover fill, and the fill held while open.
pub fn trigger<'a, M: 'a>(
    t: &'a Tokens,
    label: impl Into<Element<'a, M>>,
    open: bool,
) -> iced::widget::Button<'a, M> {
    let chevron: Text<'a> = crate::ui::icons::chevron_down()
        .size(TEXT_SM)
        .color(t.text_muted);
    button(
        row![label.into(), crate::ui::components::animated_icon(chevron)]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center)
            .height(Length::Fill),
    )
    .height(CONTROL_SM)
    .padding(Padding {
        left: SPACE_MD,
        right: SPACE_XS,
        ..Padding::ZERO
    })
    .style(move |_, status| crate::ui::components::icon_button::style(t, status, open))
}

/// Floats `panel` under `anchor` while it is `Some`. A press outside both
/// (or Escape) publishes `on_dismiss`; so does a click inside the panel,
/// after the item's own message.
pub fn popover<'a, M: Clone + 'a>(
    anchor: impl Into<Element<'a, M>>,
    panel: Option<Element<'a, M>>,
    align: Align,
    on_dismiss: M,
) -> Element<'a, M> {
    Element::new(Popover {
        anchor: anchor.into(),
        panel,
        align,
        on_dismiss,
    })
}

/// Where a `panel` sized `size` goes under an anchor at `anchor`, kept
/// inside `viewport`.
pub fn place(anchor: Rectangle, size: Size, align: Align, viewport: Size) -> Point {
    let x = match align {
        Align::Start => anchor.x,
        Align::End => anchor.x + anchor.width - size.width,
    };
    let below = anchor.y + anchor.height + GAP;
    let y = if below + size.height > viewport.height - EDGE_MARGIN {
        anchor.y - GAP - size.height
    } else {
        below
    };
    // Clamp inside the window with the edge margin on every side, so
    // a panel taller than either side's room (or an anchor hard
    // against an edge) still ends inside the window instead of
    // running past its bottom. A panel larger than the window minus
    // the margins pins to the margin; its height cap keeps that from
    // happening for scrollable panels.
    let max_x = (viewport.width - EDGE_MARGIN - size.width).max(EDGE_MARGIN);
    let max_y = (viewport.height - EDGE_MARGIN - size.height).max(EDGE_MARGIN);
    Point::new(
        x.clamp(EDGE_MARGIN.min(max_x), max_x),
        y.clamp(EDGE_MARGIN.min(max_y), max_y),
    )
}

/// The tallest a panel under `anchor` may be and still fit inside
/// `viewport`: whichever side of the anchor, below or above, has more
/// room. A panel taller than this would run off the window edge, so
/// [`PanelOverlay::layout`] caps its height here and the panel's own
/// content scrolls within the cap.
fn available_height(anchor: Rectangle, viewport: Size) -> f32 {
    let below = (viewport.height - EDGE_MARGIN - anchor.y - anchor.height - GAP).max(0.0);
    let above = (anchor.y - GAP - EDGE_MARGIN).max(0.0);
    below.max(above)
}

struct Popover<'a, M> {
    anchor: Element<'a, M>,
    panel: Option<Element<'a, M>>,
    align: Align,
    on_dismiss: M,
}

impl<M: Clone> Popover<'_, M> {
    fn widgets(&self) -> Vec<&dyn Widget<M, iced::Theme, iced::Renderer>> {
        std::iter::once(&self.anchor)
            .chain(self.panel.as_ref())
            .map(Element::as_widget)
            .collect()
    }
}

impl<M: Clone> Widget<M, iced::Theme, iced::Renderer> for Popover<'_, M> {
    fn children(&self) -> Vec<Tree> {
        self.widgets().into_iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.widgets());
    }

    fn size(&self) -> Size<Length> {
        self.anchor.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.anchor.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.anchor
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.anchor
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        self.anchor.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.anchor.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.anchor.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
        let (anchor_tree, rest) = tree.children.split_first_mut()?;
        let inner = self.anchor.as_widget_mut().overlay(
            anchor_tree,
            layout,
            renderer,
            viewport,
            translation,
        );
        let panel = match (self.panel.as_mut(), rest.first_mut()) {
            (Some(panel), Some(panel_tree)) => {
                Some(overlay::Element::new(Box::new(PanelOverlay {
                    panel,
                    tree: panel_tree,
                    anchor: layout.bounds() + translation,
                    align: self.align,
                    on_dismiss: self.on_dismiss.clone(),
                })))
            }
            _ => None,
        };
        match (inner, panel) {
            (None, None) => None,
            (Some(one), None) | (None, Some(one)) => Some(one),
            (Some(a), Some(b)) => Some(overlay::Group::with_children(vec![a, b]).overlay()),
        }
    }
}

struct PanelOverlay<'a, 'b, M> {
    panel: &'b mut Element<'a, M>,
    tree: &'b mut Tree,
    anchor: Rectangle,
    align: Align,
    on_dismiss: M,
}

impl<M: Clone> overlay::Overlay<M, iced::Theme, iced::Renderer> for PanelOverlay<'_, '_, M> {
    fn layout(&mut self, renderer: &iced::Renderer, bounds: Size) -> layout::Node {
        // Cap the panel at the room on the roomier side of the anchor, so
        // a long menu (the workspace switcher's, say) stays inside the
        // window and scrolls instead of spilling past its bottom edge.
        let limits = layout::Limits::new(
            Size::ZERO,
            Size::new(bounds.width, available_height(self.anchor, bounds)),
        );
        let node = self
            .panel
            .as_widget_mut()
            .layout(self.tree, renderer, &limits);
        let at = place(self.anchor, node.size(), self.align, bounds);
        node.move_to(at)
    }

    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        let bounds = layout.bounds();
        self.panel
            .as_widget()
            .draw(self.tree, renderer, theme, style, layout, cursor, &bounds);
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
    ) {
        let bounds = layout.bounds();
        self.panel.as_widget_mut().update(
            self.tree, event, layout, cursor, renderer, clipboard, shell, &bounds,
        );
        let over_panel = cursor.is_over(bounds);
        match event {
            // The trigger toggles the menu itself; dismissing on it too would
            // close and immediately reopen the menu.
            Event::Mouse(mouse::Event::ButtonPressed(_))
                if !over_panel && !cursor.is_over(self.anchor) =>
            {
                shell.publish(self.on_dismiss.clone());
                shell.capture_event();
            }
            // A release inside the panel dismisses only when a panel
            // item actually took it (buttons capture the release they
            // fire on). Releasing over panel padding, a label, or
            // after dragging in from outside keeps the menu open, as
            // in Bruno/Postman menus.
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if over_panel && shell.is_event_captured() =>
            {
                shell.publish(self.on_dismiss.clone());
            }
            // Enter picked the keyboard-highlighted item (the panel
            // captured it): dismiss, as a click on the item does.
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
                if matches!(key, keyboard::Key::Named(keyboard::key::Named::Enter))
                    && modifiers.is_empty()
                    && shell.is_event_captured() =>
            {
                shell.publish(self.on_dismiss.clone());
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
                if !crate::ui::settings::shortcuts::capture_active()
                    && ((matches!(key, keyboard::Key::Named(keyboard::key::Named::Escape))
                        && modifiers.is_empty())
                        || crate::ui::settings::shortcuts::active_matches(
                            "close_dialog",
                            key,
                            *modifiers,
                        )) =>
            {
                shell.publish(self.on_dismiss.clone());
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        self.panel
            .as_widget()
            .mouse_interaction(self.tree, layout, cursor, &bounds, renderer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Size = Size::new(1440.0, 900.0);

    #[test]
    fn panels_open_below_their_trigger_on_the_chosen_edge() {
        let anchor = Rectangle::new(Point::new(300.0, 50.0), Size::new(80.0, 24.0));
        let size = Size::new(200.0, 120.0);
        assert_eq!(
            place(anchor, size, Align::Start, VIEW),
            Point::new(300.0, 78.0)
        );
        assert_eq!(
            place(anchor, size, Align::End, VIEW),
            Point::new(180.0, 78.0)
        );
        let at_left_edge = Rectangle::new(Point::new(10.0, 50.0), Size::new(80.0, 24.0));
        assert_eq!(
            place(at_left_edge, size, Align::End, VIEW).x,
            EDGE_MARGIN,
            "clamped inside, keeping the edge margin"
        );
    }

    #[test]
    fn a_panel_gets_the_roomier_side_of_its_anchor() {
        // A titlebar trigger: nearly the whole window is below it.
        let titlebar = Rectangle::new(Point::new(10.0, 8.0), Size::new(80.0, 36.0));
        assert_eq!(
            available_height(titlebar, VIEW),
            900.0 - EDGE_MARGIN - 8.0 - 36.0 - GAP
        );
        // A trigger near the bottom flips the room to above it.
        let near_bottom = Rectangle::new(Point::new(1400.0, 860.0), Size::new(30.0, 24.0));
        assert_eq!(
            available_height(near_bottom, VIEW),
            860.0 - GAP - EDGE_MARGIN
        );
    }

    #[test]
    fn arrow_keys_move_the_menu_highlight_and_wrap() {
        use keyboard::key::Named;
        assert_eq!(move_highlight(None, 3, &Named::ArrowDown), Some(Some(0)));
        assert_eq!(move_highlight(None, 3, &Named::ArrowUp), Some(Some(2)));
        assert_eq!(move_highlight(Some(2), 3, &Named::ArrowDown), Some(Some(0)));
        assert_eq!(move_highlight(Some(0), 3, &Named::ArrowUp), Some(Some(2)));
        assert_eq!(move_highlight(Some(1), 3, &Named::End), Some(Some(2)));
        assert_eq!(move_highlight(Some(1), 0, &Named::ArrowDown), None);
        assert_eq!(move_highlight(Some(1), 3, &Named::Enter), None);
    }

    #[test]
    fn panels_flip_above_and_stay_inside_the_window() {
        let near_bottom = Rectangle::new(Point::new(1400.0, 860.0), Size::new(30.0, 24.0));
        let at = place(near_bottom, Size::new(200.0, 120.0), Align::Start, VIEW);
        assert_eq!(at.y, 860.0 - GAP - 120.0, "flips above");
        assert_eq!(
            at.x,
            1440.0 - EDGE_MARGIN - 200.0,
            "clamped to the right edge"
        );
    }

    #[test]
    fn a_long_panel_under_a_top_trigger_ends_above_the_window_bottom() {
        // The environment menu in an 800 px window: the chip sits
        // under the titlebar and the list is far taller than the
        // window, so the panel is capped at the room below the chip
        // and its pinned footer must land inside the window, not
        // flush with or past its bottom edge.
        let view = Size::new(1280.0, 800.0);
        let chip = Rectangle::new(Point::new(990.0, 76.0), Size::new(280.0, 36.0));
        let height = available_height(chip, view);
        let at = place(chip, Size::new(280.0, height), Align::End, view);
        assert_eq!(at.y, 76.0 + 36.0 + GAP, "opens below the chip");
        assert_eq!(
            at.y + height,
            800.0 - EDGE_MARGIN,
            "the panel bottom keeps the edge margin"
        );
        // Even a panel taller than the cap is clamped inside.
        let oversized = place(chip, Size::new(280.0, 900.0), Align::End, view);
        assert!(oversized.y >= EDGE_MARGIN);
        assert!(oversized.y + 900.0 > 800.0, "taller than the window itself");
        assert_eq!(oversized.y, EDGE_MARGIN, "pinned to the top margin");
    }

    /// The environment menu after scrolling to the bottom: the pinned
    /// footer's strip must render the same panel surface as the list
    /// body above it, not a dim/black band. Rendered through the real
    /// popover overlay + scrollable + pinned-footer path on the
    /// software renderer, wheel-scrolled to the end first.
    #[test]
    fn the_pinned_footer_renders_as_bright_as_the_scrolled_body() {
        use iced::advanced::renderer::{Headless, Style};
        use iced::widget::{Space, column, row};
        use iced::{Pixels, mouse};
        use iced_runtime::user_interface::{Cache, UserInterface};

        let t = Tokens::for_theme(0);
        let view = || -> Element<'static, String> {
            let entries: Vec<Entry<'static, String>> = (0..60)
                .map(|i| Item::new(format!("Global Env {i:02}"), format!("env-{i}")).into())
                .collect();
            let footer: Vec<Entry<'static, String>> = vec![
                Entry::Separator,
                Item::new("Manage environments...", "manage".to_owned()).into(),
            ];
            let panel = scrollable_panel_with_footer(t, entries, footer, 280.0);
            let trigger = button(text("Col01 Env 1"))
                .width(280.0)
                .height(36.0)
                .on_press("toggle".to_owned());
            column![
                Space::new().height(76.0),
                row![
                    Space::new().width(Length::Fill),
                    popover(trigger, Some(panel), Align::End, "dismiss".to_owned()),
                ],
            ]
            .into()
        };
        // The floating surfaces must not cast a blurred shadow: the
        // tiny-skia fallback draws a quad's shadow pixmap without the
        // damage clip mask, darkening panel interiors that a partial
        // redraw did not repaint, present after present.
        assert_eq!(panel_style(t).shadow.color.a, 0.0);
        assert_eq!(
            crate::ui::components::tooltip::bubble(t).shadow.color.a,
            0.0
        );
        assert_eq!(
            crate::ui::styles::tooltip_bubble(&crate::ui::theme::Palette::iced_theme_for(0))
                .shadow
                .color
                .a,
            0.0
        );
        let mut renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::ui::theme::UI_FONT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");
        let theme = crate::ui::theme::Palette::iced_theme_for(0);
        let style = Style { text_color: t.text };
        let size = Size::new(1280.0, 800.0);
        let mut cache = Cache::default();
        let mut messages: Vec<String> = Vec::new();
        // Open, then wheel the list to its bottom over several frames.
        for frame in 0..8 {
            let mut ui = UserInterface::build(view(), size, cache, &mut renderer);
            // The overlay is collected during update; draw after it,
            // as the runtime does.
            let events: &[Event] = if frame < 7 {
                &[Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Lines { x: 0.0, y: -20.0 },
                })]
            } else {
                &[]
            };
            let _ = ui.update(
                events,
                mouse::Cursor::Available(Point::new(1150.0, 400.0)),
                &mut renderer,
                &mut iced::advanced::clipboard::Null,
                &mut messages,
            );
            ui.draw(
                &mut renderer,
                &theme,
                &style,
                mouse::Cursor::Available(Point::new(1150.0, 400.0)),
            );
            cache = ui.into_cache();
        }
        let pixels = renderer.screenshot(Size::new(1280, 800), 1.0, Color::BLACK);
        if let Ok(dir) = std::env::var("NYAWIT_MENU_SHOT_DIR") {
            let _ = image::save_buffer(
                std::path::Path::new(&dir).join("env-menu.png"),
                &pixels,
                1280,
                800,
                image::ColorType::Rgba8,
            );
        }
        let at = |x: usize, y: usize| {
            let i = (y * 1280 + x) * 4;
            (pixels[i], pixels[i + 1], pixels[i + 2])
        };
        let body = at(1150, 400);
        // The footer strip sits just above the panel's bottom edge,
        // which keeps EDGE_MARGIN from the window bottom.
        let footer = at(1150, 800 - EDGE_MARGIN as usize - 20);
        eprintln!(
            "env menu pixels: body {body:?} footer {footer:?} raised {:?}",
            t.raised
        );
        assert_eq!(
            footer, body,
            "the pinned footer strip must render the panel surface, \
             as bright as the scrolled body (body {body:?}, footer {footer:?})"
        );
    }

    /// The New menu sequence from the GUI test: open the menu with
    /// the pointer still on the trigger, press Down once, then
    /// Enter. The first item must be picked — in the GUI screenshot
    /// the Export row only looked highlighted because it was the
    /// one row repainted bright while the panel shadow darkened
    /// the rest (see panel_style).
    #[test]
    fn first_down_then_enter_picks_the_first_menu_item() {
        use iced::advanced::renderer::{Headless, Style};
        use iced::keyboard::key::Named;
        use iced::widget::{Space, column, row};
        use iced::{Pixels, mouse};
        use iced_runtime::user_interface::{Cache, UserInterface};

        let t = Tokens::for_theme(0);
        let view = || -> Element<'static, String> {
            let entries: Vec<Entry<'static, String>> = vec![
                Item::new("Create Collection", "create".to_owned()).into(),
                Item::new("Open Collection", "open".to_owned()).into(),
                Entry::Separator,
                Item::new("New Request", "request".to_owned()).into(),
                Entry::Separator,
                Item::new("Export...", "export".to_owned()).into(),
                Entry::Section("Collection Folders".to_owned()),
                Item::new("Open collection folder", "folder".to_owned()).into(),
            ];
            let panel = scrollable_panel(t, entries, 280.0);
            let trigger = button(text("New"))
                .width(80.0)
                .height(36.0)
                .on_press("toggle".to_owned());
            column![
                Space::new().height(40.0),
                row![
                    Space::new().width(230.0),
                    popover(trigger, Some(panel), Align::Start, "dismiss".to_owned()),
                ],
            ]
            .into()
        };
        let mut renderer = iced::futures::executor::block_on(
            <iced::Renderer as Headless>::new(
                crate::ui::theme::UI_FONT,
                Pixels(16.0),
                Some("tiny-skia"),
            ),
        )
        .expect("software renderer");
        let theme = crate::ui::theme::Palette::iced_theme_for(0);
        let style = Style { text_color: t.text };
        let size = Size::new(1280.0, 800.0);
        let mut cache = Cache::default();
        // Pointer stays on the trigger, as after clicking New.
        let cursor = mouse::Cursor::Available(Point::new(263.0, 53.0));
        let key = |named: Named| {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(named),
                modified_key: keyboard::Key::Unidentified,
                physical_key: keyboard::key::Physical::Unidentified(
                    keyboard::key::NativeCode::Unidentified,
                ),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            })
        };
        let frames: Vec<Vec<Event>> = vec![
            vec![Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(263.0, 53.0),
            })],
            vec![key(Named::ArrowDown)],
            vec![key(Named::Enter)],
        ];
        let mut picked: Vec<String> = Vec::new();
        for events in frames {
            let mut messages: Vec<String> = Vec::new();
            {
                let mut ui = UserInterface::build(view(), size, cache, &mut renderer);
                let _ = ui.update(
                    &events,
                    cursor,
                    &mut renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut messages,
                );
                ui.draw(&mut renderer, &theme, &style, cursor);
                cache = ui.into_cache();
            }
            picked.extend(messages);
        }
        assert_eq!(picked, vec!["create".to_owned(), "dismiss".to_owned()]);
    }
}
