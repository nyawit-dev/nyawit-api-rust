//! Shell GPUI: top bar, rail ikon, sidebar, area utama (start card),
//! status bar. Ukuran dan anatomi mengikuti aplikasi iced
//! (`src/ui/layout/`, konstanta di `theme.rs`) — lihat
//! `docs/GPUI-MIGRATION.md` §4 untuk peta paritasnya. Isi panel yang
//! sesungguhnya menyusul per fase; fase ini hanya kerangka + interaksi
//! dasar (pilih panel rail, klik baris start card) sebagai bukti alur
//! state GPUI bekerja.

use gpui::{
    ClickEvent, Context, FontWeight, Hsla, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, div, img, prelude::*, px,
};

use crate::theme::{
    CONTROL_LG, CONTROL_MD, HAIRLINE, ICON_LG, ICON_MD, LINE_LG, LINE_MD, LINE_SM, MONO_FONT,
    RADIUS_LG, RADIUS_SM, RADIUS_XS, RAIL_WIDTH, SPACE_2XL, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS,
    STATUS_BAR_HEIGHT, TAB_STRIP_HEIGHT, TEXT_CAPTION, TEXT_MD, TEXT_SM, TEXT_XL, TITLE_BAR_HEIGHT,
    Tokens, UI_FONT, hsla,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Panel {
    Collections,
    History,
    Environments,
    Git,
}

impl Panel {
    fn title(self) -> &'static str {
        match self {
            Panel::Collections => "Collections",
            Panel::History => "History",
            Panel::Environments => "Environments",
            Panel::Git => "Source control",
        }
    }
}

pub struct ShellView {
    tokens: Tokens,
    theme_name: &'static str,
    panel: Panel,
    sidebar_collapsed: bool,
    status: String,
    version_panel_open: bool,
    /// Notifikasi untuk panel kanan bawah. Mesin pengumpulnya tiba
    /// bersama engine (F1 lanjutan); panel dan layout-nya sudah sama
    /// dengan iced sejak sekarang.
    notifications: Vec<String>,
}

impl ShellView {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        let theme_idx: usize = std::env::var("NYAWIT_THEME_IDX")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        Self {
            tokens: Tokens::for_theme(theme_idx),
            theme_name: crate::theme::THEMES[theme_idx.min(crate::theme::THEMES.len() - 1)].name,
            panel: Panel::Collections,
            sidebar_collapsed: false,
            status: "GPUI shell (F1) — isi panel menyusul per fase migrasi".to_string(),
            version_panel_open: false,
            notifications: Vec::new(),
        }
    }

    fn select_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.panel = panel;
        self.status = format!("Panel {} (isi menyusul di F2)", panel.title());
        cx.notify();
    }
}

fn col(c: crate::theme::Rgba) -> Hsla {
    hsla(c)
}

fn text(s: impl Into<SharedString>, size: f32, color: Hsla) -> impl IntoElement {
    let s: SharedString = s.into();
    div()
        .font_family(UI_FONT)
        .text_size(px(size))
        .text_color(color)
        .child(s)
}

/// Ikon sebagai SVG Lucide tertanam (`assets/icons/`).
///
/// Glyph font PUA tidak tergambar di GPUI/Windows (DirectWrite
/// memprioritaskan font EUDC untuk rentang private-use), jadi jalur
/// ikonnya SVG seperti Zed — bukan font `lucide` seperti di iced.
fn icon(name: &str, size: f32, color: Hsla) -> impl IntoElement {
    let data: &[u8] = match name {
        "layers" => include_bytes!("../assets/icons/layers.svg"),
        "history" => include_bytes!("../assets/icons/history.svg"),
        "globe" => include_bytes!("../assets/icons/globe.svg"),
        "git-branch" => include_bytes!("../assets/icons/git-branch.svg"),
        "settings" => include_bytes!("../assets/icons/settings.svg"),
        "search" => include_bytes!("../assets/icons/search.svg"),
        "file-plus" => include_bytes!("../assets/icons/file-plus.svg"),
        "terminal" => include_bytes!("../assets/icons/terminal.svg"),
        "file-input" => include_bytes!("../assets/icons/file-input.svg"),
        "play" => include_bytes!("../assets/icons/play.svg"),
        "arrow-left" => include_bytes!("../assets/icons/arrow-left.svg"),
        "arrow-right" => include_bytes!("../assets/icons/arrow-right.svg"),
        "bell" => include_bytes!("../assets/icons/bell.svg"),
        _ => include_bytes!("../assets/icons/search.svg"),
    };
    gpui::svg().data(data).size(px(size)).text_color(color)
}

fn logo(size_px: f32) -> impl IntoElement {
    static LOGO: std::sync::OnceLock<std::sync::Arc<gpui::Image>> = std::sync::OnceLock::new();
    let image = LOGO.get_or_init(|| {
        std::sync::Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            include_bytes!("../../../public/icon.png").to_vec(),
        ))
    });
    img(gpui::ImageSource::Image(image.clone()))
        .w(px(size_px))
        .h(px(size_px))
}

fn kbd_chip(t: &Tokens, label: &str) -> impl IntoElement {
    div()
        .h(px(20.0))
        .flex()
        .items_center()
        .px(px(6.0))
        .rounded(px(RADIUS_XS))
        .border_1()
        .border_color(col(t.border))
        .bg(col(t.canvas))
        .font_family(UI_FONT)
        .text_size(px(TEXT_CAPTION))
        .text_color(col(t.text_muted))
        .child(label.to_string())
}

impl Render for ShellView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.tokens;
        div()
            .id("nyawit-gpui-root")
            .flex()
            .flex_col()
            .size_full()
            .relative()
            .bg(col(t.canvas))
            .font_family(UI_FONT)
            .child(self.top_bar(cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(self.rail(cx))
                    .when(!self.sidebar_collapsed, |this| this.child(self.sidebar()))
                    .child(self.main_area(cx)),
            )
            .child(self.status_bar(cx))
            .when(self.version_panel_open, |this| {
                this.child(self.version_panel(cx))
            })
    }
}

impl ShellView {
    fn top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.tokens;
        div()
            .id("topbar")
            .flex()
            .flex_row()
            .items_center()
            .h(px(TITLE_BAR_HEIGHT))
            .border_b_1()
            .border_color(col(t.border))
            .child(
                div()
                    .w(px(RAIL_WIDTH))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(logo(20.0)),
            )
            .child(
                div()
                    .font_family(UI_FONT)
                    .text_size(px(TEXT_MD))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(col(t.text))
                    .child("Nyawit API"),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("palette-trigger")
                    .w(px(280.0))
                    .h(px(CONTROL_MD))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SPACE_MD))
                    .px(px(SPACE_MD))
                    .rounded(px(RADIUS_SM))
                    .bg(col(t.surface))
                    .border_1()
                    .border_color(col(t.border))
                    .cursor_pointer()
                    .hover(|s| s.bg(col(t.surface_hover)))
                    .on_click(cx.listener(|view, _ev: &ClickEvent, _w, cx| {
                        view.status = "Command palette — tiba di F5".to_string();
                        cx.notify();
                    }))
                    .child(icon("search", 14.0, col(t.text_muted)))
                    .child(text("Search or run a command", TEXT_SM, col(t.text_muted)))
                    .child(div().flex_1())
                    .child(kbd_chip(&t, "Ctrl K")),
            )
            .child(div().flex_1())
            .child(div().w(px(RAIL_WIDTH)))
    }

    fn rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.tokens;
        let mut rail = div()
            .w(px(RAIL_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.0))
            .pt(px(SPACE_XS))
            .border_r_1()
            .border_color(col(t.border));

        let items: [(Panel, &'static str, &'static str); 4] = [
            (Panel::Collections, "layers", "Collections"),
            (Panel::History, "history", "History"),
            (Panel::Environments, "globe", "Environments"),
            (Panel::Git, "git-branch", "Source control"),
        ];
        for (panel, glyph, label) in items {
            let active = self.panel == panel && !self.sidebar_collapsed;
            let icon_color = if active { t.accent } else { t.text_subtle };
            let bg = if active { Some(t.accent_soft) } else { None };
            rail = rail.child(
                div()
                    .w(px(RAIL_WIDTH - HAIRLINE))
                    .h(px(40.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id(SharedString::from(format!("rail-{label}")))
                            .size(px(34.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(RADIUS_SM))
                            .when_some(bg, |this, bg| this.bg(col(bg)))
                            .cursor_pointer()
                            .hover(move |s| if active { s } else { s.bg(col(t.hover)) })
                            .on_click(cx.listener(move |view, _ev: &ClickEvent, _w, cx| {
                                if view.panel == panel && !view.sidebar_collapsed {
                                    view.sidebar_collapsed = true;
                                    view.status = "Sidebar diciutkan".to_string();
                                } else {
                                    view.sidebar_collapsed = false;
                                    view.select_panel(panel, cx);
                                    return;
                                }
                                cx.notify();
                            }))
                            .child(icon(glyph, ICON_LG, col(icon_color))),
                    ),
            );
        }

        rail = rail.child(div().flex_1()).child(
            div()
                .w(px(RAIL_WIDTH - HAIRLINE))
                .h(px(30.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("rail-collapse")
                        .w(px(30.0))
                        .h(px(26.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(RADIUS_SM))
                        .cursor_pointer()
                        .hover(|s| s.bg(col(t.hover)))
                        .on_click(cx.listener(|view, _ev: &ClickEvent, _w, cx| {
                            view.sidebar_collapsed = !view.sidebar_collapsed;
                            cx.notify();
                        }))
                        .child(icon(
                            if self.sidebar_collapsed {
                                "arrow-right"
                            } else {
                                "arrow-left"
                            },
                            13.0,
                            col(t.text_subtle),
                        )),
                ),
        );

        let settings_active = false;
        rail.child(
            div()
                .w(px(RAIL_WIDTH - HAIRLINE))
                .h(px(40.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("rail-settings")
                        .size(px(34.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(RADIUS_SM))
                        .cursor_pointer()
                        .hover(|s| s.bg(col(t.hover)))
                        .on_click(cx.listener(|view, _ev: &ClickEvent, _w, cx| {
                            view.status =
                                "Settings — tiba di F4 (tema uji: NYAWIT_THEME_IDX)".to_string();
                            cx.notify();
                        }))
                        .child(icon(
                            "settings",
                            ICON_LG,
                            col(if settings_active {
                                t.accent
                            } else {
                                t.text_subtle
                            }),
                        )),
                ),
        )
    }

    fn sidebar(&self) -> impl IntoElement {
        let t = self.tokens;
        div()
            .w(px(264.0))
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(col(t.border))
            .child(
                div()
                    .px(px(SPACE_LG))
                    .pt(px(SPACE_MD))
                    .pb(px(SPACE_MD))
                    .font_family(UI_FONT)
                    .text_size(px(TEXT_MD))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(col(t.text))
                    .child(self.panel.title()),
            )
            .child(
                div()
                    .px(px(SPACE_LG))
                    .font_family(UI_FONT)
                    .text_size(px(TEXT_SM))
                    .line_height(px(LINE_SM))
                    .text_color(col(t.text_muted))
                    .child("Kosong pada shell F1 — pohon koleksi tiba di F2."),
            )
    }

    fn main_area(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.tokens;
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(TAB_STRIP_HEIGHT))
                    .border_b_1()
                    .border_color(col(t.border)),
            )
            .child(self.start_area(cx))
    }

    fn start_area(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .pb(px(SPACE_2XL + 64.0))
            .child(self.start_card(cx))
    }

    fn start_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.tokens;
        let mut card = div()
            .w(px(480.0))
            .flex()
            .flex_col()
            .rounded(px(RADIUS_LG))
            .bg(col(t.surface))
            .border_1()
            .border_color(col(t.border))
            .pt(px(SPACE_2XL))
            .px(px(SPACE_XL))
            .pb(px(SPACE_XL));

        card = card.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(SPACE_LG))
                .px(px(SPACE_MD))
                .pb(px(SPACE_XL))
                .child(logo(CONTROL_LG))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .font_family(UI_FONT)
                                .text_size(px(TEXT_XL))
                                .line_height(px(LINE_LG))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(col(t.text))
                                .child("Get started"),
                        )
                        .child(
                            div()
                                .w(px(380.0))
                                .font_family(UI_FONT)
                                .text_size(px(TEXT_MD))
                                .line_height(px(LINE_MD))
                                .text_color(col(t.text_muted))
                                .child(
                                    "Everything stays on this machine. No account, no telemetry.",
                                ),
                        ),
                ),
        );

        let rows: [(
            &'static str,
            &'static str,
            &'static str,
            Option<&'static str>,
            bool,
        ); 4] = [
            (
                "file-plus",
                "New request",
                "Type a URL in the bar above",
                Some("Ctrl L"),
                false,
            ),
            (
                "terminal",
                "Import cURL",
                "Paste a cURL or HTTPie command",
                Some("Ctrl I"),
                false,
            ),
            (
                "file-input",
                "Import collection",
                "Postman, OpenAPI or a Nyawit API export",
                None,
                false,
            ),
            (
                "play",
                "Try a sample request",
                "GET https://httpbin.org/json",
                None,
                true,
            ),
        ];
        for (glyph, title, detail, keys, mono_detail) in rows {
            let detail_el: gpui::AnyElement = if mono_detail {
                div()
                    .font_family(MONO_FONT)
                    .text_size(px(TEXT_SM))
                    .text_color(col(t.text_muted))
                    .child(detail.to_string())
                    .into_any()
            } else {
                div()
                    .font_family(UI_FONT)
                    .text_size(px(TEXT_SM))
                    .text_color(col(t.text_muted))
                    .child(detail.to_string())
                    .into_any()
            };
            card = card.child(
                div()
                    .id(SharedString::from(format!("start-{title}")))
                    .h(px(52.0))
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SPACE_LG))
                    .px(px(SPACE_MD))
                    .rounded(px(RADIUS_SM))
                    .cursor_pointer()
                    .hover(move |s| s.bg(col(t.surface_hover)))
                    .on_click(cx.listener(move |view, _ev: &ClickEvent, _w, cx| {
                        view.status = format!("{title} — tiba di F3/F4");
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(CONTROL_LG))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(RADIUS_SM))
                            .bg(col(t.canvas))
                            .border_1()
                            .border_color(col(t.border))
                            .child(icon(glyph, ICON_MD, col(t.accent_text))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .font_family(UI_FONT)
                                    .text_size(px(TEXT_MD))
                                    .line_height(px(LINE_MD))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(col(t.text))
                                    .child(title.to_string()),
                            )
                            .child(detail_el),
                    )
                    .when_some(keys, |this, keys| this.child(kbd_chip(&t, keys))),
            );
        }

        card.child(
            div()
                .mt(px(SPACE_LG))
                .pt(px(SPACE_LG))
                .px(px(SPACE_MD))
                .border_t_1()
                .border_color(col(t.border))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(kbd_chip(&t, "Ctrl K"))
                .child(text(
                    "searches requests and runs any command",
                    TEXT_SM,
                    col(t.text_muted),
                )),
        )
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.tokens;
        let unread = self.notifications.len();
        div()
            .h(px(STATUS_BAR_HEIGHT))
            .border_t_1()
            .border_color(col(t.border))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(SPACE_LG))
            .px(px(SPACE_LG))
            .font_family(UI_FONT)
            .text_size(px(TEXT_CAPTION))
            .text_color(col(t.text_muted))
            .child(div().flex_1().min_w_0().child(self.status.clone()))
            .child(self.theme_name)
            .child(
                div()
                    .id("version-cluster")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .px(px(SPACE_MD))
                    .py(px(2.0))
                    .rounded(px(RADIUS_SM))
                    .cursor_pointer()
                    .hover(|s| s.bg(col(t.hover)))
                    .on_click(cx.listener(|view, _ev: &ClickEvent, _w, cx| {
                        view.version_panel_open = !view.version_panel_open;
                        cx.notify();
                    }))
                    .child(icon(
                        "bell",
                        TEXT_SM,
                        col(if unread > 0 {
                            t.accent_text
                        } else {
                            t.text_muted
                        }),
                    ))
                    .when(unread > 0, |this| {
                        this.child(
                            div()
                                .px(px(SPACE_XS + 2.0))
                                .rounded(px(RADIUS_LG))
                                .bg(col(t.accent_fill))
                                .font_family(UI_FONT)
                                .text_size(px(TEXT_CAPTION))
                                .text_color(col(t.on_accent))
                                .child(if unread > 99 {
                                    "99+".to_string()
                                } else {
                                    unread.to_string()
                                }),
                        )
                    })
                    .child(
                        div()
                            .font_family(MONO_FONT)
                            .text_size(px(TEXT_SM))
                            .text_color(col(t.text))
                            .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
                    ),
            )
    }

    /// Panel versi & notifikasi kanan bawah — layout sama dengan
    /// iced (`ui/layout/status_bar.rs::version_panel`): lebar 360,
    /// teks notifikasi utuh membungkus (wrap) di dalam panel, tidak
    /// terpotong di kanan.
    fn version_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.tokens;
        let mut panel = div()
            .id("version-panel")
            .absolute()
            .right(px(SPACE_MD))
            .bottom(px(STATUS_BAR_HEIGHT + SPACE_MD))
            .w(px(360.0))
            .flex()
            .flex_col()
            .gap(px(SPACE_LG))
            .p(px(SPACE_LG))
            .rounded(px(RADIUS_LG))
            .bg(col(t.raised))
            .border_1()
            .border_color(col(t.border))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SPACE_LG))
                    .child(
                        div()
                            .font_family(UI_FONT)
                            .text_size(px(TEXT_MD))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(col(t.text))
                            .child("Nyawit API"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .font_family(MONO_FONT)
                            .text_size(px(TEXT_SM))
                            .text_color(col(t.text_muted))
                            .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
                    )
                    .child(
                        div()
                            .id("version-panel-close")
                            .cursor_pointer()
                            .font_family(UI_FONT)
                            .text_size(px(TEXT_SM))
                            .text_color(col(t.text_muted))
                            .hover(|s| s.text_color(col(t.text)))
                            .on_click(cx.listener(|view, _ev: &ClickEvent, _w, cx| {
                                view.version_panel_open = false;
                                cx.notify();
                            }))
                            .child("✕"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(SPACE_LG))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(UI_FONT)
                            .text_size(px(TEXT_SM))
                            .line_height(px(LINE_SM))
                            .text_color(col(t.text))
                            .child("Check for a newer release."),
                    )
                    .child(
                        div()
                            .id("version-check")
                            .px(px(SPACE_LG))
                            .py(px(SPACE_XS))
                            .rounded(px(RADIUS_SM))
                            .border_1()
                            .border_color(col(t.border))
                            .cursor_pointer()
                            .hover(|s| s.bg(col(t.hover)))
                            .on_click(cx.listener(|view, _ev: &ClickEvent, _w, cx| {
                                view.status = "Cek update — tiba bersama engine (F6)".to_string();
                                cx.notify();
                            }))
                            .child(text("Check for updates", TEXT_SM, col(t.text))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .font_family(UI_FONT)
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(col(t.text))
                            .child(if self.notifications.is_empty() {
                                "Notifications".to_string()
                            } else {
                                format!("Notifications ({})", self.notifications.len())
                            }),
                    )
                    .child(div().flex_1())
                    .when(!self.notifications.is_empty(), |this| {
                        this.child(
                            div()
                                .id("notifications-clear")
                                .cursor_pointer()
                                .font_family(UI_FONT)
                                .text_size(px(TEXT_SM))
                                .text_color(col(t.text_muted))
                                .hover(|s| s.text_color(col(t.text)))
                                .on_click(cx.listener(|view, _ev: &ClickEvent, _w, cx| {
                                    view.notifications.clear();
                                    cx.notify();
                                }))
                                .child("Clear"),
                        )
                    }),
            );
        if self.notifications.is_empty() {
            panel = panel.child(text("No notifications yet.", TEXT_SM, col(t.text_muted)));
        } else {
            let mut list = div()
                .id("notifications-list")
                .flex()
                .flex_col()
                .gap(px(SPACE_LG))
                .max_h(px(300.0))
                .overflow_y_scroll();
            for notification in self.notifications.iter().rev() {
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(SPACE_XS + 2.0))
                        .child(
                            div()
                                .pt(px(2.0))
                                .font_family(UI_FONT)
                                .text_size(px(TEXT_SM))
                                .text_color(col(t.text_muted))
                                .child("•"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_family(UI_FONT)
                                .text_size(px(TEXT_SM))
                                .line_height(px(LINE_SM))
                                .text_color(col(t.text))
                                .child(notification.clone()),
                        ),
                );
            }
            panel = panel.child(list);
        }
        panel
    }
}
