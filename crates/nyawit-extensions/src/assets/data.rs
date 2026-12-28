//! Theme and icon packs (kinds `theme` / `icons`): data only, no
//! permissions. A theme ships `theme.json` beside its
//! `extension.toml`:
//!
//! ```json
//! {"dark": true, "colors": {"background": "#101a12",
//!  "surface": "#18241a", "surface_variant": "#22301f",
//!  "primary": "#7fb069", "text": "#e6f0e4"}}
//! ```
//!
//! An icon pack ships `icons.json` with 24x24-style SVG paths:
//!
//! ```json
//! {"view_box": "0 0 24 24", "icons": [
//!  {"name": "folder", "path": "M3 5a2 2 0 0 1 2-2h4l2 2h8z"}]}
//! ```
//!
//! The host only reads a pack when the extension is installed and
//! enabled. Payloads are validated here — hex colours, icon names
//! and path characters, size limits — so a malformed or hostile
//! pack is refused whole instead of reaching the renderer.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::error::{ExtensionError, Result};
use crate::manifest::{ExtensionKind, Manifest, valid_extension_id};

/// The default dark theme from the registry.
pub const THEME_HUTAN_ID: &str = "dev.nyawit.theme-hutan";
/// The default light theme from the registry.
pub const THEME_SIANG_ID: &str = "dev.nyawit.theme-siang";
/// The default icon pack from the registry.
pub const ICONS_DASAR_ID: &str = "dev.nyawit.icons-dasar";

const MAX_PAYLOAD_BYTES: usize = 256 * 1024;
const MAX_ICONS: usize = 256;
const MAX_ICON_PATH_CHARS: usize = 8192;
const MAX_THEME_VARIANTS: usize = 64;
const MAX_ICON_PACK_VARIANTS: usize = 32;
const MAX_COMPONENT_STYLE_VARIANTS: usize = 32;

/// A parsed `theme.json`: a dark/light flag plus named hex
/// colours (`#rrggbb`). Missing colours are the host's to derive;
/// unknown colour names are kept so newer packs stay readable,
/// but every value must be a valid hex colour.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ThemePayload {
    /// Optional human-readable theme variant name (useful for multi-theme packs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Whether this is a dark theme.
    #[serde(default = "default_dark")]
    pub dark: bool,
    /// Colour roles by name (`background`, `surface`, `primary`,
    /// `text`, …), each `#rrggbb`.
    #[serde(default)]
    pub colors: BTreeMap<String, String>,
}

fn default_dark() -> bool {
    true
}

impl ThemePayload {
    /// One colour role as `(r, g, b)` bytes, when present.
    pub fn color(&self, role: &str) -> Option<(u8, u8, u8)> {
        parse_hex_color(self.colors.get(role)?)
    }
}

/// One icon in a pack: a name the host asks for (`folder`,
/// `send`, …) and its SVG path data in the pack's view box.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PackIcon {
    pub name: String,
    pub path: String,
}

/// A parsed `icons.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct IconPack {
    /// Optional human-readable icon pack variant name (useful for multi-pack extensions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// SVG view box the paths are drawn in.
    #[serde(default = "default_view_box")]
    pub view_box: String,
    pub icons: Vec<PackIcon>,
    /// Optional VS Code-style folder-name → icon-slug mappings (lowercased
    /// folder names such as `"auth": "lock"`, `"users": "folder_users"`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub folder_names: BTreeMap<String, String>,
    /// Optional expanded folder-name → icon-slug mappings.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub folder_names_open: BTreeMap<String, String>,
}

/// Optional clamped style token overrides from a `components.json` pack
/// (`component` capability). Every numeric value is strictly clamped so a
/// pack can reshape buttons, inputs, cards, and badges without breaking layout.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ComponentStylePayload {
    /// Optional human-readable variant name (useful for multi-style packs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_radius: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_radius: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_radius: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge_radius: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_height_delta: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding_scale: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size_delta: Option<f32>,
    /// Optional `#rrggbb` colour overrides keyed by token role:
    /// `button_bg`, `button_text`, `input_bg`, `card_bg`, `border_color`, `badge_bg`.
    #[serde(default)]
    pub colors: BTreeMap<String, String>,
}

impl PartialEq for ComponentStylePayload {
    fn eq(&self, other: &Self) -> bool {
        let bits = |v: Option<f32>| v.map(f32::to_bits);
        self.name == other.name
            && bits(self.button_radius) == bits(other.button_radius)
            && bits(self.input_radius) == bits(other.input_radius)
            && bits(self.card_radius) == bits(other.card_radius)
            && bits(self.badge_radius) == bits(other.badge_radius)
            && bits(self.button_height_delta) == bits(other.button_height_delta)
            && bits(self.padding_scale) == bits(other.padding_scale)
            && bits(self.border_width) == bits(other.border_width)
            && bits(self.font_size_delta) == bits(other.font_size_delta)
            && self.colors == other.colors
    }
}

impl Eq for ComponentStylePayload {}

impl ComponentStylePayload {
    /// One colour override as `(r, g, b)` bytes, when present and valid.
    pub fn color(&self, role: &str) -> Option<(u8, u8, u8)> {
        parse_hex_color(self.colors.get(role)?)
    }
}

fn clamp_opt(value: Option<f32>, min: f32, max: f32, field: &str) -> Result<Option<f32>> {
    match value {
        None => Ok(None),
        Some(v) if !v.is_finite() => Err(invalid(&format!(
            "components.json {field} must be a finite number"
        ))),
        Some(v) => Ok(Some(v.clamp(min, max))),
    }
}

/// Parse and validate a `components.json` style token override payload.
/// Accepts either a single style object or a bundle `{"styles": [...]}`.
pub fn parse_component_styles(bytes: &[u8]) -> Result<Vec<ComponentStylePayload>> {
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(invalid("components.json is too large"));
    }
    let value: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|e| ExtensionError::InvalidCatalog(format!("components.json: {e}")))?;
    let raw_items: Vec<serde_json::Value> = if let Some(obj) = value.as_object()
        && let Some(arr) = obj
            .get("styles")
            .or_else(|| obj.get("components"))
            .and_then(serde_json::Value::as_array)
    {
        if arr.is_empty() || arr.len() > MAX_COMPONENT_STYLE_VARIANTS {
            return Err(invalid(&format!(
                "components.json bundle must carry 1..={MAX_COMPONENT_STYLE_VARIANTS} styles"
            )));
        }
        arr.clone()
    } else {
        vec![value]
    };
    let mut out = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        let mut payload: ComponentStylePayload = serde_json::from_value(item)
            .map_err(|e| ExtensionError::InvalidCatalog(format!("components.json: {e}")))?;
        validate_component_style(&mut payload)?;
        out.push(payload);
    }
    Ok(out)
}

/// Parse and validate a single `components.json` style token override payload.
pub fn parse_component_style(bytes: &[u8]) -> Result<ComponentStylePayload> {
    parse_component_styles(bytes)?
        .into_iter()
        .next()
        .ok_or_else(|| invalid("components.json carries no styles"))
}

fn validate_component_style(payload: &mut ComponentStylePayload) -> Result<()> {
    payload.button_radius = clamp_opt(payload.button_radius, 0.0, 24.0, "button_radius")?;
    payload.input_radius = clamp_opt(payload.input_radius, 0.0, 24.0, "input_radius")?;
    payload.card_radius = clamp_opt(payload.card_radius, 0.0, 32.0, "card_radius")?;
    payload.badge_radius = clamp_opt(payload.badge_radius, 0.0, 24.0, "badge_radius")?;
    payload.button_height_delta = clamp_opt(
        payload.button_height_delta,
        -6.0,
        12.0,
        "button_height_delta",
    )?;
    payload.padding_scale = clamp_opt(payload.padding_scale, 0.6, 1.8, "padding_scale")?;
    payload.border_width = clamp_opt(payload.border_width, 0.0, 4.0, "border_width")?;
    payload.font_size_delta = clamp_opt(payload.font_size_delta, -2.0, 4.0, "font_size_delta")?;
    for (role, value) in &payload.colors {
        if role.is_empty()
            || !role
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(invalid(&format!("components.json colour role {role:?}")));
        }
        if parse_hex_color(value).is_none() {
            return Err(invalid(&format!(
                "components.json colour {role} is not #rrggbb: {value:?}"
            )));
        }
    }
    Ok(())
}

/// Build a stable, unique variant key inside an extension: `rel_path` when a
/// file contains a single variant (backward-compatible), or
/// `rel_path#<slug-or-index>` when a file bundles multiple variants.
fn variant_key(
    file: &str,
    total_in_file: usize,
    index: usize,
    name: Option<&str>,
    seen: &mut Vec<String>,
) -> String {
    let base = if total_in_file == 1 {
        file.to_owned()
    } else {
        let slug = name
            .map(|raw| {
                raw.chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() {
                            c.to_ascii_lowercase()
                        } else {
                            '-'
                        }
                    })
                    .collect::<String>()
                    .trim_matches('-')
                    .to_owned()
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| index.to_string());
        format!("{file}#{slug}")
    };
    let mut candidate = base.clone();
    let mut n = 2usize;
    while seen.contains(&candidate) {
        candidate = format!("{base}-{n}");
        n += 1;
    }
    seen.push(candidate.clone());
    candidate
}

/// Load every component style token variant declared by the extension
/// installed at `extensions_dir/<id>/`. Supports both single-object files and
/// `{"styles": [...]}` bundles across one or many paths. If the manifest omits
/// `components` and the default `components.json` is absent, returns
/// `Ok(Vec::new())` so pure-WASM `component` extensions stay valid without a
/// style file.
pub fn load_all_component_styles(
    extensions_dir: &Path,
    id: &str,
) -> Result<Vec<(Manifest, String, ComponentStylePayload)>> {
    let manifest = load_manifest(extensions_dir, id, ExtensionKind::Component)?;
    let explicit = !manifest.components.is_empty();
    let paths = manifest.component_style_paths();
    let mut out = Vec::new();
    let mut seen_keys = Vec::new();
    for file in paths {
        let full = extensions_dir.join(id).join(file);
        if !explicit && !full.exists() {
            continue;
        }
        let bytes = read_payload(extensions_dir, id, file)?;
        let styles = parse_component_styles(&bytes)?;
        let total = styles.len();
        for (idx, payload) in styles.into_iter().enumerate() {
            let key = variant_key(file, total, idx, payload.name.as_deref(), &mut seen_keys);
            out.push((manifest.clone(), key, payload));
        }
    }
    Ok(out)
}

fn default_view_box() -> String {
    "0 0 24 24".to_owned()
}

impl IconPack {
    /// The icon called `name`, when the pack provides it.
    pub fn icon(&self, name: &str) -> Option<&PackIcon> {
        self.icons.iter().find(|icon| icon.name == name)
    }

    /// Resolve a VS Code-style folder-name mapping declared by this pack
    /// (`folder_names_open` when expanded, then `folder_names`).
    pub fn folder_icon_name(&self, folder_name: &str, open: bool) -> Option<&str> {
        let lower = folder_name.trim().to_ascii_lowercase();
        let trimmed = lower.trim_start_matches(['.', '_']);
        let lookup = |key: &str| -> Option<&str> {
            if open
                && let Some(target) = self.folder_names_open.get(key)
            {
                return Some(target.as_str());
            }
            self.folder_names.get(key).map(String::as_str)
        };
        if let Some(hit) = lookup(&lower).or_else(|| lookup(trimmed)) {
            return Some(hit);
        }
        for token in trimmed.split(['-', '_', ' ', '.', '/']) {
            if !token.is_empty()
                && let Some(hit) = lookup(token)
            {
                return Some(hit);
            }
        }
        None
    }
}

/// `#rrggbb` (the `#` optional) as `(r, g, b)` bytes.
pub fn parse_hex_color(value: &str) -> Option<(u8, u8, u8)> {
    let hex = value.trim().strip_prefix('#').unwrap_or(value.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    Some((byte(0)?, byte(2)?, byte(4)?))
}

/// Parse and validate one or more theme definitions from `theme.json`.
/// Accepts either a single theme object (`{"name"?, "dark", "colors"}`) or a
/// multi-theme bundle (`{"themes": [{...}, {...}]}`).
pub fn parse_themes(bytes: &[u8]) -> Result<Vec<ThemePayload>> {
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(invalid("theme.json is too large"));
    }
    let value: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|e| ExtensionError::InvalidCatalog(format!("theme.json: {e}")))?;
    let raw_items: Vec<serde_json::Value> = if let Some(obj) = value.as_object()
        && let Some(arr) = obj.get("themes").and_then(serde_json::Value::as_array)
    {
        if arr.is_empty() || arr.len() > MAX_THEME_VARIANTS {
            return Err(invalid(&format!(
                "theme.json bundle must carry 1..={MAX_THEME_VARIANTS} themes"
            )));
        }
        arr.clone()
    } else {
        vec![value]
    };
    let mut out = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        let payload: ThemePayload = serde_json::from_value(item)
            .map_err(|e| ExtensionError::InvalidCatalog(format!("theme.json: {e}")))?;
        validate_theme(&payload)?;
        out.push(payload);
    }
    Ok(out)
}

/// Parse and validate a `theme.json` payload (single theme, or the first theme
/// in a `{"themes": [...]}` bundle). At least the `background`, `surface`,
/// `primary` and `text` roles must be present — without them the host cannot
/// paint a window — and every colour present must be `#rrggbb`.
pub fn parse_theme(bytes: &[u8]) -> Result<ThemePayload> {
    parse_themes(bytes)?
        .into_iter()
        .next()
        .ok_or_else(|| invalid("theme.json carries no themes"))
}

fn validate_theme(payload: &ThemePayload) -> Result<()> {
    for (role, value) in &payload.colors {
        if role.is_empty()
            || !role
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(invalid(&format!("theme.json colour role {role:?}")));
        }
        if parse_hex_color(value).is_none() {
            return Err(invalid(&format!(
                "theme.json colour {role} is not #rrggbb: {value:?}"
            )));
        }
    }
    for required in ["background", "surface", "primary", "text"] {
        if payload.color(required).is_none() {
            return Err(invalid(&format!(
                "theme.json is missing the {required} colour"
            )));
        }
    }
    Ok(())
}

/// Parse and validate one or more icon packs from `icons.json`.
/// Accepts either a single pack (`{"name"?, "view_box", "icons"}`) or a
/// multi-pack bundle (`{"packs": [...]}` / `{"icon_themes": [...]}` /
/// `{"icon-themes": [...]}`).
pub fn parse_icon_packs(bytes: &[u8]) -> Result<Vec<IconPack>> {
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(invalid("icons.json is too large"));
    }
    let value: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|e| ExtensionError::InvalidCatalog(format!("icons.json: {e}")))?;
    let raw_items: Vec<serde_json::Value> = if let Some(obj) = value.as_object()
        && let Some(arr) = obj
            .get("packs")
            .or_else(|| obj.get("icon_themes"))
            .or_else(|| obj.get("icon-themes"))
            .and_then(serde_json::Value::as_array)
    {
        if arr.is_empty() || arr.len() > MAX_ICON_PACK_VARIANTS {
            return Err(invalid(&format!(
                "icons.json bundle must carry 1..={MAX_ICON_PACK_VARIANTS} packs"
            )));
        }
        arr.clone()
    } else {
        vec![value]
    };
    let mut out = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        let pack: IconPack = serde_json::from_value(item)
            .map_err(|e| ExtensionError::InvalidCatalog(format!("icons.json: {e}")))?;
        validate_icon_pack(&pack)?;
        out.push(pack);
    }
    Ok(out)
}

/// Parse and validate an `icons.json` payload (single pack, or the first pack
/// in a multi-pack bundle). Icon names are lowercase slugs, unique in the
/// pack; path data may only carry SVG path commands, numbers and separators —
/// never markup — so it can be embedded in an `<svg>` document safely.
pub fn parse_icons(bytes: &[u8]) -> Result<IconPack> {
    parse_icon_packs(bytes)?
        .into_iter()
        .next()
        .ok_or_else(|| invalid("icons.json carries no packs"))
}

fn validate_icon_pack(pack: &IconPack) -> Result<()> {
    if pack.icons.is_empty() || pack.icons.len() > MAX_ICONS {
        return Err(invalid("icons.json must carry 1..=256 icons"));
    }
    if !valid_view_box(&pack.view_box) {
        return Err(invalid(&format!(
            "icons.json view_box {:?} is not four numbers",
            pack.view_box
        )));
    }
    let mut seen: Vec<&str> = Vec::new();
    for icon in &pack.icons {
        if icon.name.is_empty()
            || icon.name.len() > 64
            || !icon
                .name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return Err(invalid(&format!("icons.json icon name {:?}", icon.name)));
        }
        if seen.contains(&icon.name.as_str()) {
            return Err(invalid(&format!(
                "icons.json repeats the {} icon",
                icon.name
            )));
        }
        seen.push(&icon.name);
        if icon.path.trim().is_empty()
            || icon.path.len() > MAX_ICON_PATH_CHARS
            || !icon
                .path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b',' | b'.' | b'-' | b'+'))
        {
            return Err(invalid(&format!(
                "icons.json path for {} is not plain SVG path data",
                icon.name
            )));
        }
    }
    let valid_slug = |s: &str| {
        !s.is_empty()
            && s.len() <= 64
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    };
    for (field, map) in [
        ("folder_names", &pack.folder_names),
        ("folder_names_open", &pack.folder_names_open),
    ] {
        for (folder_key, target_slug) in map {
            if folder_key.is_empty()
                || folder_key.len() > 64
                || !folder_key.bytes().all(|b| {
                    b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || matches!(b, b'-' | b'_' | b'.' | b' ')
                })
            {
                return Err(invalid(&format!(
                    "icons.json {field} key {folder_key:?} is invalid"
                )));
            }
            if !valid_slug(target_slug) {
                return Err(invalid(&format!(
                    "icons.json {field} target {target_slug:?} for {folder_key:?} is invalid"
                )));
            }
        }
    }
    Ok(())
}

fn valid_view_box(view_box: &str) -> bool {
    let parts: Vec<&str> = view_box.split_whitespace().collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|part| part.parse::<f32>().is_ok_and(f32::is_finite))
}

/// Load the theme of the extension installed at
/// `extensions_dir/<id>/`, after checking its manifest really provides
/// the `theme` capability (id and capability). Supports both single-kind
/// themes (`theme.json`) and Zed-style multi-capability manifests
/// declaring `themes = [...]`.
/// Load every theme variant declared by the extension installed at
/// `extensions_dir/<id>/` (supports single `theme.json`, multi-file
/// `themes = [...]`, and multi-theme `{"themes": [...]}` bundles).
/// Returns `(manifest, variant_key, payload)`.
pub fn load_all_themes(
    extensions_dir: &Path,
    id: &str,
) -> Result<Vec<(Manifest, String, ThemePayload)>> {
    let manifest = load_manifest(extensions_dir, id, ExtensionKind::Theme)?;
    let paths = manifest.theme_paths();
    if paths.is_empty() {
        return Err(invalid("theme extension declares no theme file"));
    }
    let mut out = Vec::new();
    let mut seen_keys = Vec::new();
    for file in paths {
        let bytes = read_payload(extensions_dir, id, file)?;
        let variants = parse_themes(&bytes)?;
        let total = variants.len();
        for (idx, payload) in variants.into_iter().enumerate() {
            let key = variant_key(file, total, idx, payload.name.as_deref(), &mut seen_keys);
            out.push((manifest.clone(), key, payload));
        }
    }
    Ok(out)
}

/// Load every icon pack variant declared by the extension installed at
/// `extensions_dir/<id>/` (supports single `icons.json`, multi-file
/// `icon-themes = [...]`, and multi-pack `{"packs": [...]}` bundles).
/// Returns `(manifest, variant_key, pack)`.
pub fn load_all_icon_packs(
    extensions_dir: &Path,
    id: &str,
) -> Result<Vec<(Manifest, String, IconPack)>> {
    let manifest = load_manifest(extensions_dir, id, ExtensionKind::Icons)?;
    let paths = manifest.icon_theme_paths();
    if paths.is_empty() {
        return Err(invalid("icon extension declares no icon file"));
    }
    let mut out = Vec::new();
    let mut seen_keys = Vec::new();
    for file in paths {
        let bytes = read_payload(extensions_dir, id, file)?;
        let packs = parse_icon_packs(&bytes)?;
        let total = packs.len();
        for (idx, pack) in packs.into_iter().enumerate() {
            let key = variant_key(file, total, idx, pack.name.as_deref(), &mut seen_keys);
            out.push((manifest.clone(), key, pack));
        }
    }
    Ok(out)
}

pub fn load_theme(extensions_dir: &Path, id: &str) -> Result<(Manifest, ThemePayload)> {
    let manifest = load_manifest(extensions_dir, id, ExtensionKind::Theme)?;
    let file = manifest
        .theme_paths()
        .into_iter()
        .next()
        .ok_or_else(|| invalid("theme extension declares no theme file"))?;
    let bytes = read_payload(extensions_dir, id, file)?;
    Ok((manifest, parse_theme(&bytes)?))
}

/// Load the icon pack of the extension installed at
/// `extensions_dir/<id>/`, capability-checked like [`load_theme`].
pub fn load_icons(extensions_dir: &Path, id: &str) -> Result<(Manifest, IconPack)> {
    let manifest = load_manifest(extensions_dir, id, ExtensionKind::Icons)?;
    let file = manifest
        .icon_theme_paths()
        .into_iter()
        .next()
        .ok_or_else(|| invalid("icon extension declares no icon file"))?;
    let bytes = read_payload(extensions_dir, id, file)?;
    Ok((manifest, parse_icons(&bytes)?))
}

fn load_manifest(extensions_dir: &Path, id: &str, kind: ExtensionKind) -> Result<Manifest> {
    if !valid_extension_id(id) {
        return Err(invalid(&format!("invalid extension id {id:?}")));
    }
    let manifest = Manifest::from_path(&extensions_dir.join(id).join("extension.toml"))?;
    if manifest.id != id || !manifest.has_capability(kind) {
        return Err(invalid(&format!(
            "extension folder {id:?} holds {} ({}), not a {kind} pack",
            manifest.id, manifest.kind
        )));
    }
    Ok(manifest)
}

fn read_payload(extensions_dir: &Path, id: &str, file: &str) -> Result<Vec<u8>> {
    use std::io::Read as _;
    let path = extensions_dir.join(id).join(file);
    // Bounded read: the size cap must bite before a planted
    // multi-gigabyte payload is loaded whole just to be refused.
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .and_then(|payload| {
            payload
                .take(MAX_PAYLOAD_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
        })
        .map_err(|e| ExtensionError::InvalidCatalog(format!("{}: {e}", path.display())))?;
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(invalid(&format!("{file} is too large")));
    }
    Ok(bytes)
}

fn invalid(message: &str) -> ExtensionError {
    ExtensionError::InvalidCatalog(message.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HUTAN: &[u8] = br##"{"dark":true,"colors":{
        "background":"#101a12","error":"#e26d5c","on_primary":"#0c1409",
        "primary":"#7fb069","secondary":"#d9a441","success":"#8fce6e",
        "surface":"#18241a","surface_variant":"#22301f","text":"#e6f0e4",
        "text_muted":"#9db89a","warning":"#e3b341"}}"##;

    const DASAR: &[u8] = br#"{"view_box":"0 0 24 24","icons":[
        {"name":"folder","path":"M3 5a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"},
        {"name":"send","path":"M22 2 11 13M22 2l-7 20-4-9-9-4z"}]}"#;

    #[test]
    fn parses_the_default_theme_and_icon_pack_shapes() {
        let theme = parse_theme(HUTAN).expect("hutan theme parses");
        assert!(theme.dark);
        assert_eq!(theme.color("primary"), Some((0x7f, 0xb0, 0x69)));
        assert_eq!(theme.color("missing"), None);

        let pack = parse_icons(DASAR).expect("dasar icons parse");
        assert_eq!(pack.view_box, "0 0 24 24");
        assert!(pack.icon("folder").is_some());
        assert!(pack.icon("leaf").is_none());
    }

    #[test]
    fn rejects_bad_colours_missing_roles_and_markup_paths() {
        // Not a colour.
        assert!(parse_theme(br##"{"colors":{"background":"green","surface":"#ffffff","primary":"#000000","text":"#111111"}}"##).is_err());
        // Missing a required role.
        assert!(
            parse_theme(
                br##"{"colors":{"background":"#101a12","surface":"#18241a","text":"#e6f0e4"}}"##
            )
            .is_err()
        );
        // Markup smuggled into path data, duplicate names, empty pack.
        assert!(parse_icons(br#"{"icons":[{"name":"x","path":"M0 0\"/><script>"}]}"#).is_err());
        assert!(
            parse_icons(br#"{"icons":[{"name":"x","path":"M0 0"},{"name":"x","path":"M1 1"}]}"#)
                .is_err()
        );
        assert!(parse_icons(br#"{"icons":[]}"#).is_err());
        assert!(
            parse_icons(br#"{"view_box":"0 0 24","icons":[{"name":"x","path":"M0 0"}]}"#).is_err()
        );
    }

    #[test]
    fn load_checks_the_manifest_kind_and_id() {
        let dir = std::env::temp_dir().join(format!("nyawit-data-test-{}", std::process::id()));
        let ext = dir.join(THEME_HUTAN_ID);
        std::fs::create_dir_all(&ext).expect("mkdir");
        std::fs::write(
            ext.join("extension.toml"),
            "id = \"dev.nyawit.theme-hutan\"\nname = \"Hutan\"\nversion = \"0.1.0\"\napi-version = \"0.4.0\"\nkind = \"theme\"\ndescription = \"Tema.\"\nauthor = \"Nyawit Dev\"\nlicense = \"GPL-3.0-or-later\"\npermissions = []\n",
        )
        .expect("manifest");
        std::fs::write(ext.join("theme.json"), HUTAN).expect("theme");
        let (manifest, theme) = load_theme(&dir, THEME_HUTAN_ID).expect("loads");
        assert_eq!(manifest.name, "Hutan");
        assert!(theme.dark);
        // The same folder is not an icon pack, and a traversing id
        // never reaches the filesystem.
        assert!(load_icons(&dir, THEME_HUTAN_ID).is_err());
        assert!(load_theme(&dir, "../etc").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_clamps_and_rejects_bad_component_styles() {
        let parsed = parse_component_style(
            br##"{"name":"Pill","button_radius":99,"input_radius":12,"card_radius":20,"badge_radius":10,"button_height_delta":4,"padding_scale":3.0,"border_width":2.0,"font_size_delta":1.5,"colors":{"button_bg":"#112233","border_color":"#445566"}}"##,
        )
        .expect("component style parses");
        assert_eq!(parsed.name.as_deref(), Some("Pill"));
        assert_eq!(parsed.button_radius, Some(24.0));
        assert_eq!(parsed.padding_scale, Some(1.8));
        assert_eq!(parsed.color("button_bg"), Some((0x11, 0x22, 0x33)));
        assert!(parse_component_style(br#"{"colors":{"button_bg":"red"}}"#).is_err());
        assert!(parse_component_style(br##"{"colors":{"BadRole":"#112233"}}"##).is_err());
    }

    #[test]
    fn parses_multi_theme_icon_and_style_bundles() {
        let theme_bundle = br##"{"themes":[
            {"name":"Midnight Dark","dark":true,"colors":{"background":"#101018","surface":"#181824","primary":"#7aa2f7","text":"#e0e6f8"}},
            {"name":"Day Light","dark":false,"colors":{"background":"#fafafa","surface":"#ffffff","primary":"#2f6feb","text":"#1f2328"}}
        ]}"##;
        let themes = parse_themes(theme_bundle).expect("multi theme bundle");
        assert_eq!(themes.len(), 2);
        assert_eq!(themes[0].name.as_deref(), Some("Midnight Dark"));
        assert!(!themes[1].dark);
        assert!(parse_themes(br#"{"themes":[]}"#).is_err());

        let icon_bundle = br#"{"packs":[
            {"name":"Outline","view_box":"0 0 24 24","icons":[{"name":"folder","path":"M0 0h10v10z"}]},
            {"name":"Compact","view_box":"0 0 16 16","icons":[{"name":"send","path":"M0 0l10 10"}]}
        ]}"#;
        let packs = parse_icon_packs(icon_bundle).expect("multi icon bundle");
        assert_eq!(packs.len(), 2);
        assert_eq!(packs[1].name.as_deref(), Some("Compact"));
        assert!(parse_icon_packs(br#"{"packs":[]}"#).is_err());

        let style_bundle = br#"{"styles":[
            {"name":"Sharp","button_radius":2},
            {"name":"Pill","button_radius":16}
        ]}"#;
        let styles = parse_component_styles(style_bundle).expect("multi style bundle");
        assert_eq!(styles.len(), 2);
        assert_eq!(styles[0].button_radius, Some(2.0));
        assert_eq!(styles[1].button_radius, Some(16.0));
        assert!(parse_component_styles(br#"{"styles":[]}"#).is_err());

        let dir = std::env::temp_dir().join(format!("nyawit-bundle-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ext = dir.join("dev.contoh.family");
        std::fs::create_dir_all(&ext).expect("mkdir");
        std::fs::write(
            ext.join("extension.toml"),
            "id = \"dev.contoh.family\"\nname = \"Family\"\nversion = \"1.0.0\"\napi-version = \"0.4.0\"\nkind = \"theme\"\ncapabilities = [\"icons\", \"component\"]\ndescription = \"Multi family.\"\nauthor = \"Contoh\"\nlicense = \"MIT\"\npermissions = [\"ui.component\"]\n",
        )
        .expect("manifest");
        std::fs::write(ext.join("theme.json"), theme_bundle).expect("themes");
        std::fs::write(ext.join("icons.json"), icon_bundle).expect("icons");
        std::fs::write(ext.join("components.json"), style_bundle).expect("styles");

        let loaded_themes = load_all_themes(&dir, "dev.contoh.family").expect("load themes");
        assert_eq!(loaded_themes.len(), 2);
        assert_eq!(loaded_themes[0].1, "theme.json#midnight-dark");
        assert_eq!(loaded_themes[1].1, "theme.json#day-light");
        let loaded_icons = load_all_icon_packs(&dir, "dev.contoh.family").expect("load icons");
        assert_eq!(loaded_icons.len(), 2);
        assert_eq!(loaded_icons[0].1, "icons.json#outline");
        let loaded_styles =
            load_all_component_styles(&dir, "dev.contoh.family").expect("load styles");
        assert_eq!(loaded_styles.len(), 2);
        assert_eq!(loaded_styles[1].1, "components.json#pill");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
