//! The 32 px underline tab bar used by each pane: tabs on the left, an
//! optional trailing area (status, actions, a body-type menu) on the right,
//! a hairline along the bottom that the active tab's 2 px accent covers.

use std::time::Instant;

use iced::widget::{Space, button, container, row, stack, text};
use iced::{Alignment, Background, Color, Element, Length, Padding};

use crate::ui::components::menu::{self, Align, Entry, Item};
use crate::ui::components::{hairline, progress, status_dot, tooltip};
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
    overflow: Option<(bool, M, M)>,
}

impl<'a, M: Clone + 'a> TabBar<'a, M> {
    pub fn new(tokens: &'a Tokens) -> Self {
        TabBar {
            tokens,
            tabs: Vec::new(),
            trailing: None,
            progress: None,
            indicator: None,
            overflow: None,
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

    /// Tabs that do not fit go into an overflow ("…") menu at the end
    /// of the strip, like Bruno/Postman: every hidden tab is listed
    /// there and clickable, nothing is cut off unreachable. `open` is
    /// the menu state, `on_toggle` its trigger, `on_dismiss` closes it.
    pub fn overflow(mut self, open: bool, on_toggle: M, on_dismiss: M) -> Self {
        self.overflow = Some((open, on_toggle, on_dismiss));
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
        let overflow = self.overflow;
        // Bruno/Postman behaviour: tabs that fit stay in the strip,
        // the rest move into an overflow menu whose entries are the
        // hidden tabs themselves. The active tab always stays visible.
        // No scroll arrow, no tab hidden where it cannot be reached.
        let strip: Element<'a, M> = iced::widget::responsive(move |size| {
            let (visible, hidden, spacing) = split_tabs(&tabs, size.width, overflow.is_some());
            let mut row = row![]
                .spacing(spacing)
                .align_y(Alignment::Center)
                .height(TAB_BAR_HEIGHT)
                .padding(Padding {
                    left: SPACE_LG,
                    right: SPACE_MD,
                    ..Padding::ZERO
                });
            for tab in visible {
                row = row.push(tab_view(t, tab, indicator));
            }
            if !hidden.is_empty()
                && let Some((open, on_toggle, on_dismiss)) = overflow.clone()
            {
                let entries: Vec<Entry<'a, M>> = hidden
                    .iter()
                    .filter_map(|tab| {
                        tab.on_press.clone().map(|msg| {
                            let label = match tab.count {
                                Some(n) => {
                                    format!("{} ({})", tab.label, crate::ui::format::count(n))
                                }
                                None => tab.label.to_string(),
                            };
                            Entry::from(Item::new(label, msg).checked(tab.active))
                        })
                    })
                    .collect();
                let trigger = button(
                    container(crate::ui::icons::ellipsis().size(14).color(t.text_muted))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .width(24.0)
                .height(24.0)
                .padding(0)
                .on_press(on_toggle)
                .style(move |_, status| button::Style {
                    background: match status {
                        button::Status::Hovered | button::Status::Pressed => {
                            Some(Background::Color(t.hover))
                        }
                        _ if open => Some(Background::Color(t.hover)),
                        _ => None,
                    },
                    text_color: if matches!(
                        status,
                        button::Status::Hovered | button::Status::Pressed
                    ) || open
                    {
                        t.text
                    } else {
                        t.text_muted
                    },
                    border: iced::Border {
                        radius: crate::ui::theme::RADIUS_SM.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                });
                let trigger = tooltip(t, trigger, "More tabs", None);
                let panel = open.then(|| menu::scrollable_panel(t, entries, 200.0));
                row = row.push(menu::popover(trigger, panel, Align::End, on_dismiss));
            }
            container(row)
                .width(Length::Fill)
                .height(TAB_BAR_HEIGHT)
                .clip(true)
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

/// Width reserved for the overflow ("…") button.
const OVERFLOW_WIDTH: f32 = 30.0;

/// Estimated laid-out width of one tab.
fn tab_width<M>(tab: &Tab<'_, M>) -> f32 {
    let label = tab.label.chars().count() as f32 * 6.9;
    let count = tab.count.map_or(0.0, |n| {
        6.0 + crate::ui::format::count(n).len() as f32 * 6.0
    });
    let dot = if tab.dot.is_some() { 14.0 } else { 0.0 };
    label + count + dot
}

/// Split tabs into those that fit `width` and those that move to the
/// overflow menu. Without an overflow menu every tab stays. The
/// active tab is always visible: if it would overflow, it takes the
/// last visible slot and the displaced tab moves to the menu.
fn split_tabs<'a, M: Clone>(
    tabs: &[Tab<'a, M>],
    width: f32,
    has_overflow: bool,
) -> (Vec<Tab<'a, M>>, Vec<Tab<'a, M>>, f32) {
    if !has_overflow {
        return (tabs.to_vec(), Vec::new(), SPACE_XL);
    }
    let total: f32 = SPACE_LG
        + tabs.iter().map(tab_width).sum::<f32>()
        + SPACE_XL * tabs.len().saturating_sub(1) as f32
        + SPACE_MD;
    if total <= width + 0.5 {
        return (tabs.to_vec(), Vec::new(), SPACE_XL);
    }
    // Narrow pane: tighten tab spacing first, overflow the rest.
    let spacing = 10.0;
    let budget = width - SPACE_LG - SPACE_MD - OVERFLOW_WIDTH - spacing;
    let mut used = 0.0;
    let mut fit = 0;
    for tab in tabs {
        let w = tab_width(tab) + if fit > 0 { spacing } else { 0.0 };
        if used + w > budget && fit > 0 {
            break;
        }
        used += w;
        fit += 1;
    }
    let mut visible: Vec<usize> = (0..fit).collect();
    if let Some(active) = tabs.iter().position(|tab| tab.active)
        && active >= fit
        && fit > 0
    {
        visible[fit - 1] = active;
    }
    let mut hidden = Vec::new();
    let mut shown = Vec::new();
    for (i, tab) in tabs.iter().enumerate() {
        if visible.contains(&i) {
            shown.push(tab.clone());
        } else {
            hidden.push(tab.clone());
        }
    }
    (shown, hidden, spacing)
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

    fn request_tabs(active: usize) -> Vec<Tab<'static, ()>> {
        [
            "Params", "Headers", "Body", "Auth", "Assert", "Scripts", "Docs", "Settings",
        ]
        .iter()
        .enumerate()
        .map(|(i, label)| Tab::new(label, ()).active(i == active))
        .collect()
    }

    #[test]
    fn narrow_pane_moves_unfitting_tabs_to_overflow() {
        let tabs = request_tabs(0);
        let (visible, hidden, _) = split_tabs(&tabs, 320.0, true);
        assert!(!hidden.is_empty(), "some tabs overflow at 320px");
        assert_eq!(visible.len() + hidden.len(), tabs.len());
        let labels: Vec<_> = hidden.iter().map(|t| t.label).collect();
        assert!(
            labels.contains(&"Settings"),
            "hidden tabs are listed: {labels:?}"
        );
    }

    #[test]
    fn wide_pane_shows_every_tab_without_overflow() {
        let tabs = request_tabs(0);
        let (visible, hidden, _) = split_tabs(&tabs, 900.0, true);
        assert_eq!(visible.len(), tabs.len());
        assert!(hidden.is_empty());
    }

    #[test]
    fn active_tab_stays_visible_when_it_would_overflow() {
        let tabs = request_tabs(7);
        let (visible, hidden, _) = split_tabs(&tabs, 320.0, true);
        assert!(visible.iter().any(|t| t.label == "Settings" && t.active));
        assert!(!hidden.iter().any(|t| t.label == "Settings"));
    }

    #[test]
    fn zero_counts_are_hidden() {
        let tab: Tab<()> = Tab::new("Headers", ()).count(0);
        assert!(tab.count.is_none());
        assert_eq!(Tab::new("Headers", ()).count(6).count, Some(6));
    }
}
