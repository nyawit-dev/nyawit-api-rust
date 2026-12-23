//! The 32 px underline tab bar used by each pane: tabs on the left, an
//! optional trailing area (status, actions, a body-type menu) on the right,
//! a hairline along the bottom that the active tab's 2 px accent covers.

use std::time::Instant;

use iced::widget::{Space, button, container, row, scrollable, stack, text};
use iced::{Alignment, Background, Color, Element, Length, Padding};

use crate::ui::components::{hairline, progress, status_dot};
use crate::ui::theme::{
    SPACE_LG, SPACE_MD, SPACE_XL, TAB_BAR_HEIGHT, TAB_INDICATOR, TEXT_CAPTION, TEXT_SM, Tokens,
};

#[derive(Clone)]
pub struct Tab<'a, M> {
    label: &'a str,
    count: Option<usize>,
    dot: Option<Color>,
    active: bool,
    on_press: Option<M>,
}

impl<'a, M> Tab<'a, M> {
    pub fn new(label: &'a str, on_press: M) -> Self {
        Tab {
            label,
            count: None,
            dot: None,
            active: false,
            on_press: Some(on_press),
        }
    }

    /// A caption in tab position that can't be selected ("Response").
    pub fn caption(label: &'a str) -> Self {
        Tab {
            label,
            count: None,
            dot: None,
            active: false,
            on_press: None,
        }
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// A muted count after the label; zero shows nothing.
    pub fn count(mut self, n: usize) -> Self {
        self.count = (n > 0).then_some(n);
        self
    }

    /// A status dot before the label (passed / failed tests).
    pub fn dot(mut self, color: Option<Color>) -> Self {
        self.dot = color;
        self
    }
}

pub struct TabBar<'a, M> {
    tokens: &'a Tokens,
    tabs: Vec<Tab<'a, M>>,
    trailing: Option<Element<'a, M>>,
    progress: Option<Instant>,
    indicator: Option<Color>,
    scroll_id: Option<&'static str>,
    on_scroll_more: Option<M>,
}

impl<'a, M: Clone + 'a> TabBar<'a, M> {
    pub fn new(tokens: &'a Tokens) -> Self {
        TabBar {
            tokens,
            tabs: Vec::new(),
            trailing: None,
            progress: None,
            indicator: None,
            scroll_id: None,
            on_scroll_more: None,
        }
    }

    pub fn tab(mut self, tab: Tab<'a, M>) -> Self {
        self.tabs.push(tab);
        self
    }

    pub fn trailing(mut self, content: impl Into<Element<'a, M>>) -> Self {
        self.trailing = Some(content.into());
        self
    }

    /// Show the indeterminate loading bar along the bottom, sweeping since
    /// `started`.
    /// Active-tab underline colour (Bruno orange on example panes).
    pub fn indicator(mut self, color: Color) -> Self {
        self.indicator = Some(color);
        self
    }

    /// Make the tab strip scrollable under `id`, with a visible
    /// overflow chevron at its right edge whenever the tabs are wider
    /// than the pane; clicking it sends `on_scroll_more`.
    pub fn scrollable(mut self, id: &'static str, on_scroll_more: M) -> Self {
        self.scroll_id = Some(id);
        self.on_scroll_more = Some(on_scroll_more);
        self
    }

    pub fn progress(mut self, started: Option<Instant>) -> Self {
        self.progress = started;
        self
    }

    fn view(self) -> Element<'a, M> {
        let t = self.tokens;
        let indicator = self.indicator;
        let tabs = self.tabs;
        let scroll_id = self.scroll_id;
        let on_scroll_more = self.on_scroll_more;
        // The tabs scroll sideways inside the space left of the trailing
        // area, so on a narrow pane no tab is cut off and unreachable and
        // the trailing status/actions keep their natural width instead of
        // being squeezed over the tabs. Same hidden-bar strip as the main
        // tab strip; the wheel turns sideways over it. When the tabs are
        // wider than the strip, a chevron at the right edge says so and
        // scrolls them on click, so hidden tabs never look lost.
        let content_width = tabs_content_width(&tabs);
        let strip: Element<'a, M> = iced::widget::responsive(move |size| {
            let mut row = row![]
                .spacing(SPACE_XL)
                .align_y(Alignment::Center)
                .height(TAB_BAR_HEIGHT)
                .padding(Padding {
                    left: SPACE_LG,
                    right: SPACE_MD,
                    ..Padding::ZERO
                });
            for tab in tabs.iter().cloned() {
                row = row.push(tab_view(t, tab, indicator));
            }
            let mut scroller = scrollable(row)
                .direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::new().width(0).scroller_width(0),
                ))
                .width(Length::Fill)
                .height(TAB_BAR_HEIGHT);
            if let Some(id) = scroll_id {
                scroller = scroller.id(id);
            }
            let scroller = crate::ui::widgets::wheel_horizontal::wheel_horizontal(scroller);
            if content_width <= size.width + 0.5 {
                return scroller;
            }
            let chevron = button(
                crate::ui::icons::chevron_right()
                    .size(13)
                    .color(t.text_muted),
            )
            .width(22)
            .height(TAB_BAR_HEIGHT)
            .padding(0)
            .on_press_maybe(on_scroll_more.clone())
            .style(move |_, status| button::Style {
                background: Some(Background::Color(match status {
                    button::Status::Hovered | button::Status::Pressed => t.hover,
                    _ => t.canvas,
                })),
                text_color: t.text_muted,
                ..Default::default()
            });
            stack![
                scroller,
                container(chevron)
                    .width(Length::Fill)
                    .height(TAB_BAR_HEIGHT)
                    .align_x(Alignment::End),
            ]
            .width(Length::Fill)
            .height(TAB_BAR_HEIGHT)
            .into()
        })
        .width(Length::Fill)
        .height(Length::Fixed(TAB_BAR_HEIGHT))
        .into();
        let mut items = row![strip]
            .align_y(Alignment::Center)
            .height(TAB_BAR_HEIGHT);
        if let Some(trailing) = self.trailing {
            items = items.push(container(trailing).padding(Padding {
                right: SPACE_MD,
                ..Padding::ZERO
            }));
        }
        let bottom = |content: Element<'a, M>| {
            container(content)
                .height(TAB_BAR_HEIGHT)
                .width(Length::Fill)
                .align_y(Alignment::End)
        };
        let mut layers = stack![bottom(hairline(t)), items];
        if let Some(started) = self.progress {
            layers = layers.push(bottom(progress::indeterminate(t, started).into()));
        }
        layers.width(Length::Fill).height(TAB_BAR_HEIGHT).into()
    }
}

impl<'a, M: Clone + 'a> From<TabBar<'a, M>> for Element<'a, M> {
    fn from(bar: TabBar<'a, M>) -> Self {
        bar.view()
    }
}

/// Estimated laid-out width of the tab row, for deciding whether the
/// overflow chevron shows. Deliberately a touch generous: a chevron
/// that shows a few pixels early is clearer than tabs silently cut.
fn tabs_content_width<M>(tabs: &[Tab<'_, M>]) -> f32 {
    let labels: f32 = tabs
        .iter()
        .map(|tab| {
            let label = tab.label.chars().count() as f32 * 6.9;
            let count = tab.count.map_or(0.0, |n| {
                6.0 + crate::ui::format::count(n).len() as f32 * 6.0
            });
            let dot = if tab.dot.is_some() { 14.0 } else { 0.0 };
            label + count + dot
        })
        .sum();
    let spacing = SPACE_XL * tabs.len().saturating_sub(1) as f32;
    SPACE_LG + labels + spacing + SPACE_MD
}

fn tab_view<'a, M: Clone + 'a>(
    t: &'a Tokens,
    tab: Tab<'a, M>,
    indicator_color: Option<Color>,
) -> Element<'a, M> {
    let mut label = row![].spacing(SPACE_MD - 2.0).align_y(Alignment::Center);
    if let Some(color) = tab.dot {
        label = label.push(status_dot::dot(color));
    }
    label = label.push(text(tab.label).size(TEXT_SM));
    if let Some(n) = tab.count {
        label = label.push(
            text(crate::ui::format::count(n))
                .size(TEXT_CAPTION)
                .color(t.text_muted),
        );
    }
    let active = tab.active;
    let indicator =
        container(Space::new().height(TAB_INDICATOR).width(Length::Fill)).style(move |_| {
            container::Style {
                background: active
                    .then_some(Background::Color(indicator_color.unwrap_or(t.accent))),
                ..Default::default()
            }
        });
    let content = stack![
        container(label).height(Length::Fill).center_y(Length::Fill),
        container(indicator)
            .height(Length::Fill)
            .align_y(Alignment::End),
    ];
    button(content)
        .height(TAB_BAR_HEIGHT)
        .padding(0)
        .on_press_maybe(tab.on_press)
        .style(move |_, status| style(t, status, active))
        .into()
}

fn style(
    t: &Tokens,
    status: iced::widget::button::Status,
    active: bool,
) -> iced::widget::button::Style {
    use iced::widget::button::Status;
    iced::widget::button::Style {
        background: None,
        text_color: match status {
            _ if active => t.text,
            Status::Hovered | Status::Pressed => t.text,
            _ => t.text_muted,
        },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::widget::button::Status;

    #[test]
    fn active_and_hovered_tabs_read_as_text_others_muted() {
        let t = Tokens::for_theme(0);
        assert_eq!(style(t, Status::Active, true).text_color, t.text);
        assert_eq!(style(t, Status::Hovered, false).text_color, t.text);
        assert_eq!(style(t, Status::Active, false).text_color, t.text_muted);
        assert_eq!(
            style(t, Status::Disabled, false).text_color,
            t.text_muted,
            "captions stay muted"
        );
    }

    #[test]
    fn content_width_grows_with_tabs_and_counts() {
        let narrow: Vec<Tab<()>> = vec![Tab::new("Body", ()), Tab::new("Tests", ())];
        let wide: Vec<Tab<()>> = vec![
            Tab::new("Params", ()),
            Tab::new("Headers", ()).count(10),
            Tab::new("Body", ()),
            Tab::new("Auth", ()),
            Tab::new("Assert", ()),
            Tab::new("Scripts", ()),
            Tab::new("Docs", ()),
            Tab::new("Settings", ()),
        ];
        assert!(tabs_content_width(&narrow) < 200.0);
        assert!(tabs_content_width(&wide) > 420.0);
    }

    #[test]
    fn zero_counts_are_hidden() {
        let tab: Tab<()> = Tab::new("Headers", ()).count(0);
        assert!(tab.count.is_none());
        assert_eq!(Tab::new("Headers", ()).count(6).count, Some(6));
    }
}
