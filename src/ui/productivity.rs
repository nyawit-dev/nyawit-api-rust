//! Productivity panel: request chaining visual, favorites/pinned/tag
//! filter, bulk edit and the faker catalog, in one organized dialog.

use iced::widget::{Space, checkbox, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::app::AppState;
use crate::app::update::productivity::{filtered_rows, rows};
use crate::message::{BulkField, Message, ProductivityMsg};
use crate::state::productivity::ProductivityTab;
use crate::ui::components::Surface;
use crate::ui::components::button::{Size, Variant, button_on};
use crate::ui::components::field::field_on;
use crate::ui::components::menu::panel_style;
use crate::ui::components::scroll;
use crate::ui::theme::{
    HAIRLINE, MONO, RADIUS_SM, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_CAPTION, TEXT_LG, TEXT_MD,
    TEXT_SM, TEXT_XL, Tokens, UI_FONT_MEDIUM,
};

fn msg(m: ProductivityMsg) -> Message {
    Message::Productivity(m)
}

fn btn<'a>(
    t: &'static Tokens,
    label: impl Into<String>,
    variant: Variant,
    m: ProductivityMsg,
) -> Element<'a, Message> {
    button_on(t, Surface::Raised, label.into(), variant, Size::Compact)
        .on_press(msg(m))
        .into()
}

fn input<'a>(
    t: &'static Tokens,
    placeholder: &'a str,
    value: &'a str,
    on_change: impl Fn(String) -> Message + 'a,
    width: Length,
) -> Element<'a, Message> {
    text_input(placeholder, value)
        .on_input(on_change)
        .size(TEXT_MD)
        .padding([6, 8])
        .width(width)
        .style(move |_, status| field_on(t, status, Surface::Raised))
        .into()
}

fn label<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(TEXT_SM)
        .font(UI_FONT_MEDIUM)
        .color(t.text)
        .into()
}

fn muted<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into()).size(TEXT_SM).color(t.text_muted).into()
}

fn card<'a>(t: &'static Tokens, content: Element<'a, Message>) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .padding(SPACE_MD)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            border: Border {
                color: t.on_raised.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        })
        .into()
}

pub fn view(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let p = &state.productivity;
    let mut tabs = row![].spacing(SPACE_XS).align_y(Alignment::Center);
    for (tab, name) in ProductivityTab::ALL {
        tabs = tabs.push(btn(
            t,
            crate::i18n::tr(name),
            if p.tab == tab {
                Variant::Primary
            } else {
                Variant::Ghost
            },
            ProductivityMsg::TabSelected(tab),
        ));
    }
    tabs = tabs
        .push(Space::new().width(Length::Fill))
        .push(muted(
            t,
            crate::i18n::tr_format(
                "{selected} selected • {favorites} favorites • {pinned} pinned • chain {steps} steps",
                &[
                    ("selected", p.selected.len().to_string()),
                    ("favorites", p.favorites.len().to_string()),
                    ("pinned", p.pinned.len().to_string()),
                    ("steps", p.chain.len().to_string()),
                ],
            ),
        ))
        .push(btn(
            t,
            crate::i18n::tr("Close"),
            Variant::Secondary,
            ProductivityMsg::Closed,
        ));

    let body = match p.tab {
        ProductivityTab::Requests => requests_tab(state, t),
        ProductivityTab::Chain => chain_tab(state, t),
        ProductivityTab::Bulk => bulk_tab(state, t),
        ProductivityTab::Faker => faker_tab(state, t),
    };
    let mut content = column![
        text(crate::i18n::tr("Chain • Favorites • Bulk • Faker"))
            .size(TEXT_XL)
            .font(UI_FONT_MEDIUM)
            .color(t.text),
        muted(
            t,
            crate::i18n::tr(
                "Favorites, pins and the chain are stored locally in the app session — Bruno collection files are not changed. Bulk edit writes existing request fields.",
            ),
        ),
        tabs,
        body,
    ]
    .spacing(SPACE_MD);
    if let Some(note) = &p.note {
        content = content.push(text(note.clone()).size(TEXT_SM).color(t.accent));
    }
    let card = container(content)
        .width(Length::Fill)
        .max_width(980.0)
        .height(680.0)
        .padding(Padding {
            top: SPACE_XL,
            right: SPACE_XL,
            bottom: SPACE_XL,
            left: SPACE_XL,
        })
        .style(move |_| panel_style(t));
    crate::ui::widgets::overlay::modal_layer(card, msg(ProductivityMsg::Closed), move |card| {
        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .center(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(t.scrim)),
                ..Default::default()
            })
            .into()
    })
}

fn requests_tab<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let p = &state.productivity;
    let all = rows(state);
    let tags = nyawit_core::productivity::all_tags(all.iter().map(|r| r.request));
    let filtered = filtered_rows(state);
    let mut chips = row![label(t, crate::i18n::tr("Tag:"))]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center);
    chips = chips.push(btn(
        t,
        crate::i18n::tr("all"),
        if p.filter.tag.is_empty() {
            Variant::Primary
        } else {
            Variant::Ghost
        },
        ProductivityMsg::TagFilterChanged(String::new()),
    ));
    for tag in tags.iter().take(14) {
        chips = chips.push(btn(
            t,
            tag.clone(),
            if &p.filter.tag == tag {
                Variant::Primary
            } else {
                Variant::Ghost
            },
            ProductivityMsg::TagFilterChanged(tag.clone()),
        ));
    }
    let filters = column![
        row![
            input(
                t,
                crate::i18n::tr("Search name, URL, or tag…"),
                &p.filter.query,
                |v| msg(ProductivityMsg::QueryChanged(v)),
                Length::FillPortion(3)
            ),
            input(
                t,
                crate::i18n::tr("Filter tag…"),
                &p.filter.tag,
                |v| msg(ProductivityMsg::TagFilterChanged(v)),
                Length::FillPortion(1)
            ),
            checkbox(p.filter.only_favorites)
                .label(crate::i18n::tr("Favorites only"))
                .on_toggle(|on| msg(ProductivityMsg::OnlyFavoritesToggled(on)))
                .size(14)
                .text_size(TEXT_SM),
            checkbox(p.filter.only_pinned)
                .label(crate::i18n::tr("Pinned only"))
                .on_toggle(|on| msg(ProductivityMsg::OnlyPinnedToggled(on)))
                .size(14)
                .text_size(TEXT_SM),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
        chips,
        row![
            muted(
                t,
                crate::i18n::tr_format(
                    "{shown} of {total} requests • pinned & favorites first",
                    &[
                        ("shown", filtered.len().to_string()),
                        ("total", all.len().to_string()),
                    ],
                )
            ),
            Space::new().width(Length::Fill),
            btn(
                t,
                crate::i18n::tr("Select filtered"),
                Variant::Secondary,
                ProductivityMsg::SelectFiltered
            ),
            btn(
                t,
                crate::i18n::tr("Clear selection"),
                Variant::Ghost,
                ProductivityMsg::ClearSelection
            ),
            btn(
                t,
                crate::i18n::tr("Selected → Chain"),
                Variant::Secondary,
                ProductivityMsg::AddSelectedToChain
            ),
            btn(
                t,
                crate::i18n::tr("Bulk edit selected"),
                Variant::Primary,
                ProductivityMsg::TabSelected(ProductivityTab::Bulk)
            ),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_MD);

    let mut list = column![].spacing(SPACE_XS);
    if filtered.is_empty() {
        list = list.push(muted(
            t,
            crate::i18n::tr("No matching requests. Loosen the filter or open a collection first."),
        ));
    }
    for row_item in filtered.iter().take(200) {
        let key = row_item.key.clone();
        let fav = p.favorites.contains(&key);
        let pin = p.pinned.contains(&key);
        let selected = p.selected.contains(&key);
        let tags_text = if row_item.request.tags.is_empty() {
            String::new()
        } else {
            format!("  [{}]", row_item.request.tags.join(", "))
        };
        let title = format!(
            "{}  {} — {}{}",
            row_item.request.method.as_str(),
            row_item.request.name,
            row_item.collection,
            tags_text
        );
        let url: String = row_item.request.url.chars().take(96).collect();
        let key_check = key.clone();
        list = list.push(card(
            t,
            row![
                checkbox(selected)
                    .on_toggle(move |on| msg(ProductivityMsg::SelectedToggled(
                        key_check.clone(),
                        on
                    )))
                    .size(16),
                column![
                    text(title).size(TEXT_MD).font(UI_FONT_MEDIUM).color(t.text),
                    text(url).size(TEXT_CAPTION).font(MONO).color(t.text_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                btn(
                    t,
                    if fav {
                        crate::i18n::tr("★ Favorite")
                    } else {
                        crate::i18n::tr("☆ Favorite")
                    },
                    if fav {
                        Variant::Primary
                    } else {
                        Variant::Ghost
                    },
                    ProductivityMsg::FavoriteToggled(key.clone())
                ),
                btn(
                    t,
                    if pin {
                        crate::i18n::tr("Pinned")
                    } else {
                        crate::i18n::tr("Pin")
                    },
                    if pin {
                        Variant::Primary
                    } else {
                        Variant::Ghost
                    },
                    ProductivityMsg::PinToggled(key.clone())
                ),
                btn(
                    t,
                    crate::i18n::tr("+ Chain"),
                    Variant::Secondary,
                    ProductivityMsg::AddToChain(key.clone())
                ),
                btn(
                    t,
                    crate::i18n::tr("Open"),
                    Variant::Ghost,
                    ProductivityMsg::OpenRequest(key),
                ),
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center)
            .into(),
        ));
    }
    if filtered.len() > 200 {
        list = list.push(muted(
            t,
            crate::i18n::tr_format(
                "Showing the first 200 of {total} — narrow the filter for the rest.",
                &[("total", filtered.len().to_string())],
            ),
        ));
    }
    column![filters, scroll::visible(t, list).height(Length::Fill)]
        .spacing(SPACE_MD)
        .into()
}

fn chain_tab<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let p = &state.productivity;
    let live: std::collections::HashMap<String, String> = rows(state)
        .into_iter()
        .map(|r| {
            (
                r.key,
                format!("{} {}", r.request.method.as_str(), r.request.name),
            )
        })
        .collect();
    let mut list = column![].spacing(SPACE_XS);
    if p.chain.is_empty() {
        list = list.push(muted(
            t,
            crate::i18n::tr(
                "The chain is empty. On the Request tab, tick requests then “Selected → Chain”, or use the + Chain button on a request.",
            ),
        ));
    }
    for (index, step) in p.chain.iter().enumerate() {
        let name = live.get(&step.key).cloned().unwrap_or_else(|| {
            crate::i18n::tr_format("{name} (not found)", &[("name", step.name.clone())])
        });
        let arrow = if index + 1 < p.chain.len() {
            crate::i18n::tr("↓ variables flow to the next step")
        } else {
            ""
        };
        list = list.push(card(
            t,
            column![
                row![
                    text(format!("{}", index + 1))
                        .size(TEXT_LG)
                        .font(UI_FONT_MEDIUM)
                        .color(t.accent),
                    checkbox(step.enabled)
                        .label(crate::i18n::tr("Active"))
                        .on_toggle(move |on| msg(ProductivityMsg::ChainStepEnabled(index, on)))
                        .size(14)
                        .text_size(TEXT_SM),
                    text(name)
                        .size(TEXT_MD)
                        .font(UI_FONT_MEDIUM)
                        .color(t.text)
                        .width(Length::Fill),
                    btn(
                        t,
                        "↑",
                        Variant::Ghost,
                        ProductivityMsg::ChainStepMoved(index, true)
                    ),
                    btn(
                        t,
                        "↓",
                        Variant::Ghost,
                        ProductivityMsg::ChainStepMoved(index, false)
                    ),
                    btn(
                        t,
                        crate::i18n::tr("Delete"),
                        Variant::Ghost,
                        ProductivityMsg::ChainStepRemoved(index)
                    ),
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
                row![
                    label(t, crate::i18n::tr("Extract to variable")),
                    input(
                        t,
                        crate::i18n::tr("e.g. token"),
                        &step.extract_var,
                        move |v| msg(ProductivityMsg::ChainExtractVarChanged(index, v)),
                        Length::Fixed(170.0)
                    ),
                    label(t, crate::i18n::tr("from")),
                    input(
                        t,
                        "$.data.token / header:X-Id / $status",
                        &step.extract_path,
                        move |v| msg(ProductivityMsg::ChainExtractPathChanged(index, v)),
                        Length::Fill
                    ),
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
                muted(t, arrow),
            ]
            .spacing(SPACE_XS)
            .into(),
        ));
    }
    let mut outcomes = column![].spacing(SPACE_XS);
    for outcome in &p.chain_outcomes {
        outcomes = outcomes.push(card(
            t,
            row![
                text(if outcome.passed { "✓" } else { "✗" })
                    .size(TEXT_MD)
                    .color(if outcome.passed {
                        t.accent
                    } else {
                        t.on_raised.status.error
                    }),
                text(format!("{} — HTTP {}", outcome.name, outcome.status))
                    .size(TEXT_MD)
                    .color(t.text)
                    .width(Length::Fixed(300.0)),
                muted(t, outcome.note.clone()),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center)
            .into(),
        ));
    }
    column![
        muted(
            t,
            crate::i18n::tr(
                "Steps run in order. Extracted values are available as {{variable}} in the next step and override the environment. A failed extraction or transport error stops the chain. Secrets are shown masked.",
            ),
        ),
        row![
            btn(
                t,
                if p.chain_running {
                    crate::i18n::tr("Running…")
                } else {
                    crate::i18n::tr("▶ Run chain")
                },
                Variant::Primary,
                ProductivityMsg::ChainRun,
            ),
            btn(
                t,
                crate::i18n::tr("Clear chain"),
                Variant::Ghost,
                ProductivityMsg::ChainCleared,
            ),
            btn(
                t,
                crate::i18n::tr("Add request"),
                Variant::Secondary,
                ProductivityMsg::TabSelected(ProductivityTab::Requests),
            ),
        ].spacing(SPACE_XS),
        scroll::visible(t, column![list, outcomes].spacing(SPACE_MD)).height(Length::Fill),
    ].spacing(SPACE_MD).into()
}

fn bulk_tab<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let p = &state.productivity;
    let field =
        |label_text: &'static str, placeholder: &'static str, value: &'a str, which: BulkField| {
            row![
                text(label_text)
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text)
                    .width(Length::Fixed(190.0)),
                input(
                    t,
                    placeholder,
                    value,
                    move |v| msg(ProductivityMsg::BulkFieldChanged(which, v)),
                    Length::Fill
                ),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center)
        };
    column![
        muted(
            t,
            crate::i18n::tr_format(
                "Applying to {count} selected requests. Empty fields change nothing; applying twice does not duplicate tags/headers. Clean open tabs follow the result, dirty tabs stay dirty.",
                &[("count", p.selected.len().to_string())],
            ),
        ),
        card(t, column![
            label(t, crate::i18n::tr("Tag")),
            field(crate::i18n::tr("Add tag"), "smoke, regression", &p.bulk_add_tags, BulkField::AddTags),
            field(crate::i18n::tr("Remove tag"), "wip", &p.bulk_remove_tags, BulkField::RemoveTags),
        ].spacing(SPACE_MD).into()),
        card(t, column![
            label(t, crate::i18n::tr("Header")),
            field(crate::i18n::tr("Upsert header"), "X-Team", &p.bulk_header_name, BulkField::HeaderName),
            field(crate::i18n::tr("Header value"), "{{team}}", &p.bulk_header_value, BulkField::HeaderValue),
            field(crate::i18n::tr("Remove header"), "X-Old", &p.bulk_remove_header, BulkField::RemoveHeader),
        ].spacing(SPACE_MD).into()),
        card(t, column![
            label(t, crate::i18n::tr("URL & method")),
            field(crate::i18n::tr("Replace URL text"), "old.example.com", &p.bulk_url_from, BulkField::UrlFrom),
            field(crate::i18n::tr("With"), "new.example.com", &p.bulk_url_to, BulkField::UrlTo),
            field(crate::i18n::tr("Method (empty = keep)"), "GET / POST / PUT / PATCH / DELETE / HEAD / OPTIONS", &p.bulk_method, BulkField::Method),
        ].spacing(SPACE_MD).into()),
        row![
            btn(
                t,
                crate::i18n::tr("Apply bulk edit"),
                Variant::Primary,
                ProductivityMsg::BulkApplied,
            ),
            btn(
                t,
                crate::i18n::tr("Select requests"),
                Variant::Secondary,
                ProductivityMsg::TabSelected(ProductivityTab::Requests),
            ),
        ].spacing(SPACE_XS),
        Space::new().height(Length::Fill),
    ].spacing(SPACE_MD).into()
}

fn faker_tab<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let p = &state.productivity;
    let mut list = column![].spacing(SPACE_XS);
    for (token, description, preview) in &p.faker_preview {
        list = list.push(card(
            t,
            row![
                text(format!("{{{{{token}}}}}"))
                    .size(TEXT_SM)
                    .font(MONO)
                    .color(t.accent)
                    .width(Length::Fixed(230.0)),
                muted(t, crate::i18n::tr_owned(description)),
                text(preview.clone())
                    .size(TEXT_SM)
                    .font(MONO)
                    .color(t.text)
                    .width(Length::Fill),
                btn(
                    t,
                    crate::i18n::tr("Insert into URL"),
                    Variant::Secondary,
                    ProductivityMsg::FakerInserted(token.clone())
                ),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center)
            .into(),
        ));
    }
    column![
        row![
            muted(
                t,
                crate::i18n::tr(
                    "Dynamic variables & faker values are generated fresh at every reference, in the URL, headers, body, and auth. A dynamic token wins over an environment variable of the same name.",
                ),
            ),
            Space::new().width(Length::Fill),
            btn(
                t,
                crate::i18n::tr("↻ Regenerate"),
                Variant::Secondary,
                ProductivityMsg::FakerRegenerated,
            ),
        ].spacing(SPACE_MD).align_y(Alignment::Center),
        scroll::visible(t, list).height(Length::Fill),
    ].spacing(SPACE_MD).into()
}

#[cfg(test)]
mod screenshot_tests {
    use iced::advanced::graphics::text::font_system;
    use iced::advanced::renderer::{Headless, Style};
    use iced::{Color, Pixels, Size, mouse};
    use iced_runtime::user_interface::{Cache, UserInterface};

    use super::*;
    use crate::domain::collection::{Collection, SavedRequest};
    use crate::domain::request::HttpMethod;
    use crate::state::productivity::ChainOutcome;
    use crate::test_support::TempDir;
    use crate::ui::theme::UI_FONT;

    /// `NYAWIT_SHOT_DIR=<dir> cargo test --bin nyawit productivity_shots -- --ignored --nocapture`
    #[test]
    #[ignore = "screenshot harness: renders the productivity panel tabs to PNG"]
    fn productivity_shots() {
        let dir = std::env::var("NYAWIT_SHOT_DIR")
            .unwrap_or_else(|_| "/tmp/nyawit-productivity-shots".into());
        std::fs::create_dir_all(&dir).unwrap();
        {
            let mut fonts = font_system().write().unwrap();
            for bytes in [
                include_bytes!("../../assets/fonts/lucide.ttf").as_slice(),
                include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf").as_slice(),
                include_bytes!("../../assets/fonts/NotoSans-Regular.ttf").as_slice(),
                include_bytes!("../../assets/fonts/NotoSans-Medium.ttf").as_slice(),
            ] {
                fonts.load_font(std::borrow::Cow::Borrowed(bytes));
            }
        }
        let scratch = TempDir::new("productivity-shots");
        let mut state = crate::app::scratch_state(scratch.path().to_path_buf());
        let collection = Collection::new("CalypsoX APIs".into());
        let mk = |name: &str, method: HttpMethod, url: &str, tags: &[&str]| {
            let mut request = SavedRequest::new_in(collection.id.clone(), name.into());
            request.method = method;
            request.url = url.into();
            request.tags = tags.iter().map(|t| (*t).to_owned()).collect();
            request
        };
        let requests = vec![
            mk(
                "Login",
                HttpMethod::Post,
                "https://api.example.com/auth/login",
                &["auth", "smoke"],
            ),
            mk(
                "My profile",
                HttpMethod::Get,
                "https://api.example.com/me",
                &["auth"],
            ),
            mk(
                "List items",
                HttpMethod::Get,
                "https://api.example.com/items?page=1",
                &["smoke", "regression"],
            ),
            mk(
                "Create item",
                HttpMethod::Post,
                "https://api.example.com/items",
                &["regression"],
            ),
            mk(
                "Delete item",
                HttpMethod::Delete,
                "https://api.example.com/items/{{itemId}}",
                &["wip"],
            ),
        ];
        let keys: Vec<String> = requests
            .iter()
            .map(|r| nyawit_core::productivity::request_key(&collection.id, &r.id))
            .collect();
        state.requests.insert(collection.id.clone(), requests);
        state.collections.push(collection);
        state.productivity.open = true;
        state.productivity.favorites.insert(keys[0].clone());
        state.productivity.favorites.insert(keys[2].clone());
        state.productivity.pinned.insert(keys[0].clone());
        state.productivity.selected = keys.iter().take(3).cloned().collect();
        let mut login_step =
            nyawit_core::productivity::ChainStep::new(keys[0].clone(), "Login".into());
        login_step.extract_var = "token".into();
        login_step.extract_path = "$.data.token".into();
        let mut items_step =
            nyawit_core::productivity::ChainStep::new(keys[2].clone(), "List items".into());
        items_step.extract_var = "itemId".into();
        items_step.extract_path = "$.items[0].id".into();
        state.productivity.chain = vec![
            login_step,
            items_step,
            nyawit_core::productivity::ChainStep::new(keys[4].clone(), "Delete item".into()),
        ];
        state.productivity.chain_outcomes = vec![
            ChainOutcome {
                name: "Login".into(),
                status: 200,
                note: "token = ••••••".into(),
                passed: true,
            },
            ChainOutcome {
                name: "List items".into(),
                status: 200,
                note: "itemId = 42".into(),
                passed: true,
            },
        ];
        state.productivity.bulk_add_tags = "smoke".into();
        state.productivity.bulk_header_name = "X-Team".into();
        state.productivity.bulk_header_value = "nyawit".into();
        state.productivity.bulk_url_from = "api.example.com".into();
        state.productivity.bulk_url_to = "staging.example.com".into();
        state.productivity.refresh_faker_preview();

        let mut renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            UI_FONT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");
        let mut cache: Option<Cache> = None;
        for (tab, name) in [
            (ProductivityTab::Requests, "01-request-favorites-pin-tag"),
            (ProductivityTab::Chain, "02-chain-visual"),
            (ProductivityTab::Bulk, "03-bulk-edit"),
            (ProductivityTab::Faker, "04-faker"),
        ] {
            state.productivity.tab = tab;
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
            let pixels = renderer.screenshot(Size::new(1280, 800), 1.0, Color::BLACK);
            assert_eq!(pixels.len(), 1280 * 800 * 4, "screenshot {name}");
            let path = format!("{dir}/{name}.png");
            image::save_buffer(&path, &pixels, 1280, 800, image::ColorType::Rgba8)
                .expect("write png");
            eprintln!("SHOT {path}");
        }
    }
}
