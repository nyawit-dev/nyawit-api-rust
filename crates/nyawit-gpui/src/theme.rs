//! Theme tokens for the GPUI frontend.
//!
//! Format data dan rumus turunan token di-port dari aplikasi iced
//! (`src/ui/theme.rs` di root package) sebagai spesifikasi: tabel 9 tema
//! sama nilainya, rumus `Tokens::from_spec` yang sama, tanpa tipe iced.
//! Warna disimpan sebagai RGBA float `[r, g, b, a]` (0..=1) dan diubah ke
//! `gpui::Hsla` saat menggambar.

use gpui::Hsla;

/// Warna RGBA float, kanal 0..=1.
pub type Rgba = [f32; 4];

pub const fn rgb(r: f32, g: f32, b: f32) -> Rgba {
    [r, g, b, 1.0]
}

const fn rgba8(r: u8, g: u8, b: u8) -> Rgba {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
}

/// Ubah warna RGBA float ke `Hsla` GPUI (hue 0..=1).
pub fn hsla(c: Rgba) -> Hsla {
    let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let lightness = (max + min) / 2.0;
    let delta = max - min;
    let saturation = if delta == 0.0 || lightness == 0.0 || lightness == 1.0 {
        0.0
    } else {
        delta / (1.0 - (2.0 * lightness - 1.0).abs())
    };
    let hue_deg = if delta == 0.0 {
        0.0
    } else if max == c[0] {
        60.0 * ((c[1] - c[2]) / delta).rem_euclid(6.0)
    } else if max == c[1] {
        60.0 * ((c[2] - c[0]) / delta + 2.0)
    } else {
        60.0 * ((c[0] - c[1]) / delta + 4.0)
    };
    Hsla {
        h: hue_deg / 360.0,
        s: saturation,
        l: lightness,
        a: c[3],
    }
}

// ── Design tokens (sama dengan theme.rs iced) ───────────────────────────────

pub const TEXT_CAPTION: f32 = 11.0;
pub const TEXT_SM: f32 = 12.0;
pub const TEXT_MD: f32 = 13.0;
pub const TEXT_XL: f32 = 18.0;
pub const LINE_SM: f32 = 18.0;
pub const LINE_MD: f32 = 20.0;
pub const LINE_LG: f32 = 24.0;
pub const ICON_SM: f32 = 12.0;
pub const ICON_MD: f32 = 14.0;
pub const ICON_LG: f32 = 16.0;
pub const RADIUS_XS: f32 = 4.0;
pub const RADIUS_SM: f32 = 6.0;
pub const RADIUS_LG: f32 = 10.0;
pub const SPACE_XS: f32 = 4.0;
pub const SPACE_MD: f32 = 8.0;
pub const SPACE_LG: f32 = 12.0;
pub const SPACE_XL: f32 = 16.0;
pub const SPACE_2XL: f32 = 24.0;
pub const RAIL_WIDTH: f32 = 48.0;
pub const ROW_HEIGHT: f32 = 28.0;
pub const TABLE_ROW_HEIGHT: f32 = 32.0;
pub const TAB_BAR_HEIGHT: f32 = 32.0;
pub const STATUS_BAR_HEIGHT: f32 = 28.0;
pub const TAB_STRIP_HEIGHT: f32 = 36.0;
pub const CONTROL_SM: f32 = 24.0;
pub const CONTROL_MD: f32 = 28.0;
pub const CONTROL_LG: f32 = 32.0;
pub const DOT: f32 = 6.0;
pub const HAIRLINE: f32 = 1.0;
/// Tinggi title row kustom iced (`TAB_STRIP_HEIGHT - 1`).
pub const TITLE_BAR_HEIGHT: f32 = TAB_STRIP_HEIGHT - HAIRLINE;

pub const UI_FONT: &str = "Noto Sans";
pub const MONO_FONT: &str = "JetBrains Mono";
pub const ICON_FONT: &str = "lucide";

// ── Spesifikasi tema (nilai sama dengan tabel THEMES di iced) ───────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MethodColors {
    pub get: Rgba,
    pub post: Rgba,
    pub put: Rgba,
    pub patch: Rgba,
    pub delete: Rgba,
    pub other: Rgba,
}

impl MethodColors {
    pub fn for_method(&self, method: &str) -> Rgba {
        match method.to_ascii_uppercase().as_str() {
            "GET" => self.get,
            "POST" => self.post,
            "PUT" => self.put,
            "PATCH" => self.patch,
            "DELETE" => self.delete,
            _ => self.other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatusColors {
    pub success: Rgba,
    pub warning: Rgba,
    pub client_error: Rgba,
    pub error: Rgba,
}

const DARK_METHODS: MethodColors = MethodColors {
    get: rgb(0.133, 0.773, 0.478),
    post: rgb(0.988, 0.580, 0.110),
    put: rgb(0.506, 0.549, 0.973),
    patch: rgb(0.710, 0.482, 0.961),
    delete: rgb(0.973, 0.443, 0.443),
    other: rgb(0.631, 0.631, 0.667),
};

const DARK_STATUS: StatusColors = StatusColors {
    success: rgb(0.133, 0.773, 0.478),
    warning: rgb(0.984, 0.749, 0.184),
    client_error: rgb(0.976, 0.502, 0.204),
    error: rgb(0.973, 0.443, 0.443),
};

const LIGHT_METHODS: MethodColors = MethodColors {
    get: rgb(0.082, 0.502, 0.239),
    post: rgb(0.761, 0.255, 0.047),
    put: rgb(0.114, 0.306, 0.847),
    patch: rgb(0.494, 0.133, 0.808),
    delete: rgb(0.725, 0.110, 0.110),
    other: rgb(0.278, 0.333, 0.412),
};

const LIGHT_STATUS: StatusColors = StatusColors {
    success: rgb(0.082, 0.502, 0.239),
    warning: rgb(0.631, 0.384, 0.027),
    client_error: rgb(0.761, 0.255, 0.047),
    error: rgb(0.725, 0.110, 0.110),
};

pub struct ThemeSpec {
    pub name: &'static str,
    pub dark: bool,
    pub background: Rgba,
    pub surface: Rgba,
    pub surface_high: Rgba,
    pub surface_raised: Rgba,
    pub row_odd: Rgba,
    pub border: Rgba,
    pub border_subtle: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub text_subtle: Rgba,
    pub accent: Rgba,
    pub hover: Rgba,
    pub chrome: Rgba,
    pub syntax_theme: Option<&'static str>,
    pub methods: MethodColors,
    pub status: StatusColors,
    pub accent_text: Option<Rgba>,
}

pub const THEMES: &[ThemeSpec] = &[
    ThemeSpec {
        name: "Violet",
        dark: true,
        background: rgb(0.047, 0.051, 0.078),
        surface: rgb(0.082, 0.090, 0.133),
        surface_high: rgb(0.114, 0.125, 0.180),
        surface_raised: rgb(0.149, 0.161, 0.227),
        row_odd: rgb(0.066, 0.071, 0.106),
        border: rgb(0.243, 0.263, 0.353),
        border_subtle: rgb(0.145, 0.157, 0.227),
        text: rgb(0.953, 0.957, 0.984),
        text_muted: rgb(0.608, 0.635, 0.722),
        text_subtle: rgb(0.408, 0.435, 0.533),
        accent: rgb(0.541, 0.478, 1.000),
        hover: rgb(0.102, 0.110, 0.161),
        chrome: rgb(0.031, 0.035, 0.055),
        methods: DARK_METHODS,
        status: DARK_STATUS,
        accent_text: None,
        syntax_theme: Some("base16-eighties.dark"),
    },
    ThemeSpec {
        name: "Amber",
        dark: true,
        background: rgb(0.071, 0.067, 0.063),
        surface: rgb(0.114, 0.106, 0.098),
        surface_high: rgb(0.161, 0.149, 0.137),
        surface_raised: rgb(0.208, 0.192, 0.176),
        row_odd: rgb(0.090, 0.084, 0.078),
        border: rgb(0.320, 0.293, 0.261),
        border_subtle: rgb(0.190, 0.176, 0.161),
        text: rgb(0.973, 0.965, 0.953),
        text_muted: rgb(0.650, 0.620, 0.580),
        text_subtle: rgb(0.460, 0.435, 0.405),
        accent: rgb(0.988, 0.580, 0.110),
        hover: rgb(0.145, 0.135, 0.125),
        chrome: rgb(0.050, 0.047, 0.043),
        methods: DARK_METHODS,
        status: DARK_STATUS,
        accent_text: None,
        syntax_theme: Some("base16-mocha.dark"),
    },
    ThemeSpec {
        name: "Midnight",
        dark: true,
        background: rgb(0.055, 0.059, 0.072),
        surface: rgb(0.095, 0.101, 0.123),
        surface_high: rgb(0.140, 0.149, 0.178),
        surface_raised: rgb(0.185, 0.196, 0.230),
        row_odd: rgb(0.076, 0.081, 0.099),
        border: rgb(0.280, 0.300, 0.350),
        border_subtle: rgb(0.175, 0.186, 0.220),
        text: rgb(0.965, 0.973, 0.988),
        text_muted: rgb(0.620, 0.645, 0.695),
        text_subtle: rgb(0.440, 0.470, 0.530),
        accent: rgb(0.557, 0.420, 0.965),
        hover: rgb(0.125, 0.133, 0.160),
        chrome: rgb(0.040, 0.043, 0.053),
        methods: DARK_METHODS,
        status: DARK_STATUS,
        accent_text: None,
        syntax_theme: Some("base16-ocean.dark"),
    },
    ThemeSpec {
        name: "Nord",
        dark: true,
        background: rgb(0.145, 0.161, 0.192),
        surface: rgb(0.180, 0.204, 0.243),
        surface_high: rgb(0.216, 0.243, 0.283),
        surface_raised: rgb(0.263, 0.298, 0.369),
        row_odd: rgb(0.160, 0.180, 0.216),
        border: rgb(0.320, 0.356, 0.420),
        border_subtle: rgb(0.230, 0.255, 0.300),
        text: rgb(0.925, 0.937, 0.957),
        text_muted: rgb(0.700, 0.725, 0.765),
        text_subtle: rgb(0.500, 0.525, 0.565),
        accent: rgb(0.533, 0.753, 0.816),
        hover: rgb(0.200, 0.224, 0.263),
        chrome: rgb(0.122, 0.137, 0.163),
        methods: DARK_METHODS,
        status: DARK_STATUS,
        accent_text: None,
        syntax_theme: Some("base16-ocean.dark"),
    },
    ThemeSpec {
        name: "Dracula",
        dark: true,
        background: rgb(0.157, 0.165, 0.212),
        surface: rgb(0.184, 0.192, 0.239),
        surface_high: rgb(0.208, 0.220, 0.267),
        surface_raised: rgb(0.267, 0.278, 0.353),
        row_odd: rgb(0.145, 0.153, 0.196),
        border: rgb(0.330, 0.345, 0.420),
        border_subtle: rgb(0.230, 0.242, 0.300),
        text: rgb(0.973, 0.973, 0.949),
        text_muted: rgb(0.700, 0.700, 0.760),
        text_subtle: rgb(0.500, 0.500, 0.560),
        accent: rgb(1.000, 0.475, 0.776),
        hover: rgb(0.220, 0.230, 0.290),
        chrome: rgb(0.125, 0.133, 0.173),
        methods: DARK_METHODS,
        status: DARK_STATUS,
        accent_text: None,
        syntax_theme: Some("base16-eighties.dark"),
    },
    ThemeSpec {
        name: "Kanagawa",
        dark: true,
        background: rgb(0.122, 0.122, 0.157),
        surface: rgb(0.102, 0.102, 0.133),
        surface_high: rgb(0.165, 0.165, 0.216),
        surface_raised: rgb(0.212, 0.212, 0.275),
        row_odd: rgb(0.086, 0.086, 0.114),
        border: rgb(0.329, 0.329, 0.427),
        border_subtle: rgb(0.176, 0.196, 0.255),
        text: rgb(0.863, 0.843, 0.729),
        text_muted: rgb(0.706, 0.667, 0.529),
        text_subtle: rgb(0.447, 0.443, 0.412),
        accent: rgb(0.494, 0.612, 0.847),
        hover: rgb(0.133, 0.196, 0.286),
        chrome: rgb(0.086, 0.086, 0.114),
        methods: DARK_METHODS,
        status: DARK_STATUS,
        accent_text: None,
        syntax_theme: Some("base16-eighties.dark"),
    },
    ThemeSpec {
        name: "Solarized",
        dark: true,
        background: rgb(0.000, 0.169, 0.212),
        surface: rgb(0.027, 0.212, 0.259),
        surface_high: rgb(0.043, 0.243, 0.293),
        surface_raised: rgb(0.070, 0.280, 0.330),
        row_odd: rgb(0.000, 0.145, 0.184),
        border: rgb(0.220, 0.370, 0.400),
        border_subtle: rgb(0.100, 0.260, 0.300),
        text: rgb(0.933, 0.910, 0.835),
        text_muted: rgb(0.600, 0.655, 0.655),
        text_subtle: rgb(0.420, 0.500, 0.520),
        accent: rgb(0.149, 0.545, 0.824),
        hover: rgb(0.055, 0.230, 0.275),
        chrome: rgb(0.000, 0.130, 0.165),
        methods: DARK_METHODS,
        status: DARK_STATUS,
        accent_text: None,
        syntax_theme: Some("Solarized (dark)"),
    },
    ThemeSpec {
        name: "Light",
        dark: false,
        background: rgb(0.965, 0.972, 0.984),
        surface: rgb(0.996, 0.997, 1.000),
        surface_high: rgb(0.925, 0.941, 0.965),
        surface_raised: rgb(0.890, 0.914, 0.949),
        row_odd: rgb(0.977, 0.982, 0.991),
        border: rgb(0.737, 0.776, 0.835),
        border_subtle: rgb(0.847, 0.875, 0.918),
        text: rgb(0.105, 0.124, 0.158),
        text_muted: rgb(0.355, 0.400, 0.475),
        text_subtle: rgb(0.460, 0.510, 0.590),
        accent: rgb(0.557, 0.420, 0.965),
        hover: rgb(0.939, 0.950, 0.969),
        chrome: rgb(0.925, 0.940, 0.963),
        methods: LIGHT_METHODS,
        status: LIGHT_STATUS,
        accent_text: Some(rgb(0.427, 0.157, 0.851)),
        syntax_theme: Some("InspiredGitHub"),
    },
    ThemeSpec {
        name: "Hutan Malam",
        dark: true,
        background: rgb(0.043, 0.082, 0.071),
        surface: rgb(0.067, 0.129, 0.106),
        surface_high: rgb(0.090, 0.176, 0.141),
        surface_raised: rgb(0.122, 0.227, 0.180),
        row_odd: rgb(0.055, 0.110, 0.090),
        border: rgba8(47, 81, 66),
        border_subtle: rgb(0.114, 0.200, 0.161),
        text: rgb(0.863, 0.933, 0.886),
        text_muted: rgb(0.561, 0.682, 0.612),
        text_subtle: rgb(0.369, 0.490, 0.420),
        accent: rgb(0.290, 0.871, 0.502),
        hover: rgb(0.086, 0.153, 0.122),
        chrome: rgb(0.027, 0.063, 0.047),
        methods: DARK_METHODS,
        status: DARK_STATUS,
        accent_text: None,
        syntax_theme: Some("base16-ocean.dark"),
    },
];

// ── Tokens turunan (rumus sama dengan Tokens::from_spec di iced) ─────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyntaxColors {
    pub key: Rgba,
    pub string: Rgba,
    pub number: Rgba,
    pub literal: Rgba,
    pub punctuation: Rgba,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RaisedTokens {
    pub border: Rgba,
    pub text_muted: Rgba,
    pub hover: Rgba,
    pub selected: Rgba,
    pub methods: MethodColors,
    pub status: StatusColors,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    pub dark: bool,
    pub canvas: Rgba,
    pub surface: Rgba,
    pub raised: Rgba,
    pub hover: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub text_subtle: Rgba,
    pub accent: Rgba,
    pub accent_text: Rgba,
    pub accent_soft: Rgba,
    pub on_accent: Rgba,
    pub methods: MethodColors,
    pub status: StatusColors,
    pub accent_fill: Rgba,
    pub error_fill: Rgba,
    pub error_soft: Rgba,
    pub surface_hover: Rgba,
    pub on_raised: RaisedTokens,
    pub scrim: Rgba,
    pub shadow: Rgba,
    pub syntax: SyntaxColors,
}

const WHITE: Rgba = rgb(1.0, 1.0, 1.0);
const BLACK: Rgba = rgb(0.0, 0.0, 0.0);

const DARK_SYNTAX: [Rgba; 3] = [
    rgb(0.647, 0.839, 0.655),
    rgb(0.961, 0.663, 0.498),
    rgb(0.490, 0.769, 0.894),
];
const LIGHT_SYNTAX: [Rgba; 3] = [
    rgb(0.039, 0.420, 0.208),
    rgb(0.706, 0.255, 0.047),
    rgb(0.114, 0.306, 0.847),
];

impl Tokens {
    pub fn for_theme(idx: usize) -> Tokens {
        let spec = &THEMES[idx.min(THEMES.len() - 1)];
        Self::from_spec(spec)
    }

    fn from_spec(spec: &ThemeSpec) -> Tokens {
        let canvas = spec.surface;
        let raised = if spec.dark {
            spec.surface_raised
        } else {
            WHITE
        };
        let accent_text = spec
            .accent_text
            .unwrap_or_else(|| readable(spec.accent, canvas, 4.5));
        Tokens {
            dark: spec.dark,
            canvas,
            surface: spec.surface_high,
            raised,
            hover: spec.hover,
            border: spec.border_subtle,
            border_strong: spec.border,
            text: spec.text,
            text_muted: spec.text_muted,
            text_subtle: spec.text_subtle,
            accent: spec.accent,
            accent_text,
            accent_soft: soft(spec.accent, spec.dark),
            on_accent: if contrast(WHITE, spec.accent) >= 3.0 {
                WHITE
            } else {
                spec.chrome
            },
            methods: spec.methods,
            status: spec.status,
            accent_fill: accent_fill(spec),
            error_fill: error_fill(spec),
            error_soft: soft(spec.status.error, spec.dark),
            surface_hover: mix(
                spec.surface_high,
                spec.text,
                if spec.dark { 0.05 } else { 0.035 },
            ),
            on_raised: raised_tokens(spec, raised),
            scrim: if spec.dark {
                [0.0, 0.0, 0.0, 0.5]
            } else {
                [0.059, 0.090, 0.165, 0.28]
            },
            shadow: if spec.dark {
                [0.0, 0.0, 0.0, 0.45]
            } else {
                [0.059, 0.090, 0.165, 0.16]
            },
            syntax: syntax_colors(spec, accent_text),
        }
    }

    pub fn status_color(&self, code: u16) -> Rgba {
        match code {
            200..=299 => self.status.success,
            300..=399 => self.accent_text,
            400..=499 => self.status.client_error,
            0 | 500..=599 => self.status.error,
            _ => self.text_muted,
        }
    }

    pub fn method_color(&self, method: &str) -> Rgba {
        if method.eq_ignore_ascii_case("WS") {
            self.accent_text
        } else {
            self.methods.for_method(method)
        }
    }
}

fn syntax_colors(spec: &ThemeSpec, accent_text: Rgba) -> SyntaxColors {
    let [string, number, literal] = if spec.dark { DARK_SYNTAX } else { LIGHT_SYNTAX };
    SyntaxColors {
        key: accent_text,
        string,
        number,
        literal,
        punctuation: spec.text_muted,
    }
}

const ERROR_FILL_CONTRAST: f32 = 5.5;
const ERROR_FILL_MIN_SATURATION: f32 = 0.65;

fn error_fill(spec: &ThemeSpec) -> Rgba {
    let (hue, saturation, mut lightness) = hsl(spec.status.error);
    let saturation = saturation.max(ERROR_FILL_MIN_SATURATION);
    while lightness > 0.0
        && contrast(WHITE, from_hsl(hue, saturation, lightness)) < ERROR_FILL_CONTRAST
    {
        lightness -= 0.01;
    }
    from_hsl(hue, saturation, lightness.max(0.0))
}

fn hsl(c: Rgba) -> (f32, f32, f32) {
    let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let lightness = (max + min) / 2.0;
    let delta = max - min;
    let saturation = if delta == 0.0 {
        0.0
    } else {
        delta / (1.0 - (2.0 * lightness - 1.0).abs())
    };
    let hue = if max == c[0] {
        60.0 * ((c[1] - c[2]) / delta).rem_euclid(6.0)
    } else if max == c[1] {
        60.0 * ((c[2] - c[0]) / delta + 2.0)
    } else {
        60.0 * ((c[0] - c[1]) / delta + 4.0)
    };
    (hue, saturation, lightness)
}

fn from_hsl(hue: f32, saturation: f32, lightness: f32) -> Rgba {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let x = chroma * (1.0 - ((hue / 60.0).rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match hue {
        h if h < 60.0 => (chroma, x, 0.0),
        h if h < 120.0 => (x, chroma, 0.0),
        h if h < 180.0 => (0.0, chroma, x),
        h if h < 240.0 => (0.0, x, 0.0 + chroma),
        h if h < 300.0 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let m = lightness - chroma / 2.0;
    rgb(r + m, g + m, b + m)
}

fn accent_fill(spec: &ThemeSpec) -> Rgba {
    if contrast(WHITE, spec.accent) >= 3.0 {
        readable(spec.accent, WHITE, 4.5)
    } else {
        spec.accent
    }
}

fn raised_tokens(spec: &ThemeSpec, raised: Rgba) -> RaisedTokens {
    let lift = |c: Rgba, min: f32| readable(c, raised, min);
    let m = spec.methods;
    let st = spec.status;
    RaisedTokens {
        border: if spec.dark {
            spec.border
        } else {
            spec.border_subtle
        },
        text_muted: lift(spec.text_muted, 4.5),
        hover: mix(raised, spec.text, if spec.dark { 0.06 } else { 0.04 }),
        selected: if spec.dark {
            mix(raised, spec.accent, 0.16)
        } else {
            soft(spec.accent, false)
        },
        methods: MethodColors {
            get: lift(m.get, 3.0),
            post: lift(m.post, 3.0),
            put: lift(m.put, 3.0),
            patch: lift(m.patch, 3.0),
            delete: lift(m.delete, 3.0),
            other: lift(m.other, 3.0),
        },
        status: StatusColors {
            success: lift(st.success, 4.5),
            warning: lift(st.warning, 4.5),
            client_error: lift(st.client_error, 4.5),
            error: lift(st.error, 4.5),
        },
    }
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    rgb(
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    )
}

fn soft(color: Rgba, dark: bool) -> Rgba {
    if dark {
        rgb(color[0] * 0.22, color[1] * 0.22, color[2] * 0.24)
    } else {
        rgb(
            1.0 - (1.0 - color[0]) * 0.18,
            1.0 - (1.0 - color[1]) * 0.18,
            1.0 - (1.0 - color[2]) * 0.18,
        )
    }
}

fn readable(fg: Rgba, bg: Rgba, min: f32) -> Rgba {
    let target = if luminance(bg) < 0.5 { WHITE } else { BLACK };
    let mut c = fg;
    for step in 1..=20 {
        if contrast(c, bg) >= min {
            break;
        }
        let t = step as f32 * 0.05;
        c = rgb(
            fg[0] + (target[0] - fg[0]) * t,
            fg[1] + (target[1] - fg[1]) * t,
            fg[2] + (target[2] - fg[2]) * t,
        );
    }
    c
}

fn luminance(c: Rgba) -> f32 {
    fn lin(v: f32) -> f32 {
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

pub fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn hex(c: Rgba) -> String {
        format!(
            "#{:02x}{:02x}{:02x}",
            (c[0].clamp(0.0, 1.0) * 255.0).round() as u8,
            (c[1].clamp(0.0, 1.0) * 255.0).round() as u8,
            (c[2].clamp(0.0, 1.0) * 255.0).round() as u8
        )
    }

    #[test]
    fn violet_accent_fill_matches_iced_mockup() {
        assert_eq!(hex(Tokens::for_theme(0).accent_fill), "#6e62cc");
    }

    #[test]
    fn body_text_reads_on_all_surfaces() {
        for (i, spec) in THEMES.iter().enumerate() {
            let t = Tokens::for_theme(i);
            for (label, bg) in [
                ("canvas", t.canvas),
                ("surface", t.surface),
                ("raised", t.raised),
            ] {
                assert!(
                    contrast(t.text, bg) >= 4.5,
                    "{}: text on {label}",
                    spec.name
                );
            }
        }
    }

    #[test]
    fn raised_hover_differs_from_raised() {
        for (i, spec) in THEMES.iter().enumerate() {
            let t = Tokens::for_theme(i);
            assert_ne!(t.on_raised.hover, t.raised, "{}", spec.name);
        }
    }
}
