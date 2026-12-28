# Rancangan Lengkap: Extension “Layar Sendiri” (gaya VS Code) untuk Nyawit

Dokumen ini merancang agar extension bisa membuat layar/UI sendiri dan bisa dibuka dari **command/menu/sidebar**, masuk ke **Settings**, tampil sebagai **view/tab di aplikasi**, dan (tahap lanjut) sebagai **window**. Desainnya menyesuaikan arsitektur Nyawit sekarang (
yawit-extensions + AppState/SidebarMsg + UiTree + store/install/permission).

---

## 1. Tujuan

1. Extension bisa berkontribusi UI sendiri (bukan hanya theme/icon/snippet).
2. Extension bisa dibuka lewat:
   - sidebar/icon/panel,
   - command palette / menu / tombol,
   - halaman Settings,
   - area utama aplikasi (tab/panel view),
   - (opsional tahap lanjut) window OS terpisah.
3. Tetap aman: sandbox WASM, permission explicit, host mengontrol window/layout.
4. Konsisten dengan pola Nyawit: async task + stale-result guard + state reconcile.

Non-goal awal:
- Tidak memberi extension akses render native langsung / HTML arbitrary / akses filesystem jaringan bebas.
- Tidak menjalankan JS extension model seperti VS Code; runtime tetap WASM + deklarasi manifest.

---

## 2. Konsep Utama

### 2.1 Dua lapis kontribusi
- **Deklaratif (manifest)**: mendaftarkan command, view, menu, settings, activation event. Host bisa validasi tanpa menjalankan kode.
- **Programatik (WASM guest)**: merender UI (UiTree) dan menangani event/action untuk view yang butuh logika.

### 2.2 Host-owned surfaces
Extension tidak “membuat window” langsung. Extension minta host membuka *surface*; host yang membuat tab/dialog/window dan me-render UiTree.

### 2.3 Satu kontrak event/action
UI extension bersifat deklaratif:
- Host render UiTree.
- User interaksi -> host kirim UiEvent ke extension.
- Extension balas UiAction[].
- Host mengeksekusi action yang diizinkan.

Ini selaras dengan UiTree/UiEvent yang sudah ada di 
yawit-extensions.

---

## 3. Surface (tempat layar extension muncul)

| Surface | Placement manifest | Perilaku | Prioritas |
|---|---|---|---|
| Sidebar view | sidebar | Panel di dock kanan/sidebar extension host (sudah ada arah) | P0 |
| Bottom panel | panel | Dock bawah (sudah ada arah) | P0 |
| Main tab/view | main_tab (alias 	ab) | Layar penuh di area utama aplikasi, seperti tab/view sendiri | P0 |
| Dialog/modal | dialog | Modal untuk setup/konfirmasi/detail | P1 |
| Settings section | settings | Section/page di Settings (host-rendered container) | P0 |
| OS window | window | Window iced terpisah (opsional) | P2 |

Catatan: ViewPlacement saat ini (sidebar/panel/tab/dialog) perlu diperluas/alias:
- tambah Settings dan Window (atau representasi internal terpisah dari “dock view”).
- tetap terima alias lama (workspace, ottom, ight, modal) agar manifest lama valid.

---

## 4. Perubahan Manifest (extension.toml)

Perluas manifest (target **single canonical contract `api-version = "0.4.0"`** — kontrak lama `0.1.x`–`0.3.x` telah dihapus sesuai keputusan arsitektur).

`	oml
id = "com.acme.request-linter"
name = "Request Linter"
version = "1.0.0"
api-version = "0.4"
kind = "ui"
description = "Lint request before send"
author = "Acme"
license = "MIT"
permissions = ["ui.panel", "variables.read"]

entry = "ext.wasm" # wajib untuk ui/code kinds

# 1) Command contribution
[[commands]]
id = "com.acme.request-linter.open"
title = "Open Request Linter"
category = "Lint"
icon = "search"          # opsional, icon key host
when = "workspace_open"  # opsional activation hint/filter

# 2) View contribution (layar)
[[views]]
id = "main"
title = "Request Linter"
location = "main_tab"    # sidebar | panel | main_tab | dialog | settings | window
command = "com.acme.request-linter.open" # entrypoint
icon = "search"
closable = true
singleton = true         # default true

# 3) Menu contribution
[[menus]]
location = "sidebar.extensions" # lihat tabel menu
command = "com.acme.request-linter.open"
title = "Request Linter"        # opsional override
priority = 100

[[menus]]
location = "request.context"
command = "com.acme.request-linter.lint_current"

# 4) Settings contribution (deklaratif sederhana)
[[settings]]
key = "enabled_rules"
title = "Enabled Rules"
type = "string"
default = "all"
section = "Request Linter" # grouping di Settings page

# 5) Settings page/view contribution (kompleks)
[[settings_pages]]
id = "config"
title = "Request Linter"
view = "settings"        # menunjuk views.id yang placement=settings

# 6) Activation events (lazy load)
[activation]
events = [
  "onCommand:com.acme.request-linter.open",
  "onView:com.acme.request-linter.main",
  "onStartup" # hati-hati, butuh izin/justifikasi
]
`

### 4.1 Aturan validasi manifest
- id command/view/menu/settings unik dalam extension.
- iews.command (jika ada) harus menunjuk command yang ada.
- settings_pages.view harus menunjuk view dengan placement settings.
- location view/menu harus dikenal.
- Permission harus sesuai kind/matrix.
- onStartup activation boleh ada tapi diperlakukan privileged (warning di UI; atau butuh permission/flag khusus). Default: lazy.
- Batasan ukuran/jumlah: max commands/views/menus/settings (mis. 64/32/64/128) untuk mencegah payload UI berbahaya/berat.

### 4.2 Perluasan type (Rust)
Di crates/nyawit-extensions/src/manifest.rs:
- ViewPlacement tambah MainTab, Settings, Window (nama internal), parser menerima alias:
  - main_tab|tab|workspace|editor -> MainTab
  - settings|settings_page -> Settings
  - window -> Window
- ContributedView tambah field opsional:
  - command: Option<String>
  - icon: Option<String>
  - singleton: Option<bool> (default true)
  - closable: Option<bool> (default true)
- ContributedCommand tambah icon, when.
- Tambah ContributedMenu { location, command, title?, priority?, when? }.
- Tambah ContributedSettingsPage { id, title, view }.
- Manifest tambah menus, settings_pages, ctivation.

---

## 5. Permission Model

Gunakan permission yang sudah ada + tambah yang spesifik UI surface.

### 5.1 Permission baru (usulan)
- ui.panel (sudah ada) = boleh tampilkan view sidebar/panel/dialog/main_tab.
- ui.settings = boleh kontribusi settings page/section custom view.
- ui.window = boleh buka OS window terpisah (tahap P2, lebih sensitif).
- ui.command (opsional) = mendaftarkan command; bisa juga implisit dari kind ui.
- storage / 
etwork / collections.read|write / ariables.read tetap dipakai sesuai kebutuhan.

### 5.2 Matrix (tambahan)
- ui: boleh ui.panel, ui.settings, ui.window (jika disetujui), ariables.read.
- kind non-ui tidak boleh render view kecuali diberi capability UI eksplisit (atau pakai multi-capability design yang sudah ada; tapi tetap harus pass matrix).

### 5.3 Enforcement
- Saat install/update: tampilkan diff permission (sudah ada pola).
- Saat open view: cek grant + health + quarantine.
- Saat handle event menghasilkan action: cek permission action (mis. open_url perlu izin/confirm policy; network/storage sudah punya host budget).
- Semua action gagal ditolak dengan error yang jelas (toast + log extension).

---

## 6. Host API (WASM Contract)

Tetap pakai WIT/component model. Reuse ui-extension world yang ada, diperluas.

### 6.1 View lifecycle (WIT arah)
`wit
interface ui {
  record ui-context {
    view-id: string,
    placement: string,      // sidebar|panel|main_tab|dialog|settings|window
    theme: string,          // dark/light id
    locale: string,
    workspace-open: bool,
    extension-id: string,
  }

  record ui-event {
    kind: string,           // mount|click|input|change|submit|close|tick|focus
    action: string,         // action id dari UiNode
    value: option<string>,
    payload: option<string> // json kecil untuk data terstruktur
  }

  record ui-action {
    kind: string,           // none|open_view|close_view|toast|log|set_setting|emit_command|...
    target: option<string>,
    payload: option<string>
  }

  render: func(view-id: string, context: ui-context) -> result<string, string>; // UiTree JSON
  on-event: func(view-id: string, event: ui-event) -> result<list<ui-action>, string>;
}
`

Catatan implementasi Nyawit saat ini: ender(view_id,state_json) + handle_event(view_id,event_json) sudah ada pola. Bisa dipertahankan untuk kompatibilitas, lalu tambah context kaya secara bertahap.

### 6.2 Action yang diizinkan host (whitelist)
Aksi aman awal:
- 	oast { level, message }
- log { level, message }
- open_view { extension_id?, view_id, placement? }
- close_view { view_id }
- ocus_view { view_id }
- set_setting { key, value } (hanya setting extension itu sendiri)
- un_command { command_id, args? } (command yang terdaftar/diizinkan)
- copy_text { text } (opsional, bisa perlu confirm)
- open_external_url { url } (harus permission/policy + konfirmasi)

Aksi ditolak/ditunda:
- akses file/path arbitrary
- buka window tanpa permission
- set setting extension lain
- network langsung dari action (network tetap lewat host API berpermission)

### 6.3 Batasan runtime
Pertahankan/terapkan:
- fuel budget, memory cap, timeout watchdog.
- max UiTree nodes/depth/text/action bytes (sudah ada konstanta).
- max actions per event (mis. 32).
- max log/toast payload.
- event handler gagal -> quarantine counter/crash guard (sudah ada pola).

---

## 7. State Aplikasi (refactor state extension)

Tambahkan state terpusat agar tidak stale.

### 7.1 ExtensionsState (baru, di src/state/extensions.rs)
`ust
pub struct ExtensionsState {
    // registry/install
    pub installed: InstalledRegistry,
    pub stores: StoreRegistry,
    pub store_catalogs: BTreeMap<String, CatalogState>,

    // user choices
    pub active_theme: Option<VariantRef>,
    pub active_icons: Option<VariantRef>,
    pub active_component_style: Option<VariantRef>,
    pub active_component_slots: BTreeMap<String, SlotChoice>, // Auto/None/Provider
    pub disabled_snippet_packs: BTreeSet<String>,
    pub default_auth_extension: Option<String>,
    pub theme_prefers_builtin: bool,
    pub icons_prefers_builtin: bool,

    // contributed runtime
    pub contributed_commands: BTreeMap<String, CommandContribution>, // key = ext::command
    pub contributed_views: BTreeMap<String, ViewContribution>,
    pub contributed_menus: Vec<MenuContribution>,
    pub contributed_settings: BTreeMap<String, Vec<ContributedSetting>>,
    pub contributed_settings_pages: Vec<SettingsPageContribution>,

    // open runtime surfaces
    pub open_sidebar_views: BTreeMap<ViewKey, OpenViewState>,
    pub open_main_views: BTreeMap<ViewKey, OpenViewState>, // tab/panel utama
    pub open_dialog: Option<OpenViewState>,
    pub open_settings_view: Option<ViewKey>,
    pub open_windows: BTreeMap<WindowIdKey, OpenViewState>, // P2

    // async guards
    pub op_seq: u64,
    pub pending_ops: BTreeMap<u64, PendingExtOp>,
}
`

OpenViewState:
`ust
pub struct OpenViewState {
    pub extension_id: String,
    pub view_id: String,
    pub placement: ViewPlacement,
    pub title: String,
    pub loading: bool,
    pub tree: Option<UiTree>,
    pub last_error: Option<String>,
    pub op: u64, // stale guard
}
`

### 7.2 Fungsi penting
- econcile_extensions(state):
  - scan installed+enabled+healthy+not quarantined
  - rebuild contributions (commands/views/menus/settings/pages)
  - rebuild available data packs/slots
  - validate pilihan user aktif; fallback aman jika provider hilang/disable
  - tutup view yang extension-nya tidak lagi valid
- egin_ext_op() / is_stale(op).

---

## 8. Message / Event Flow (Iced)

Tambahkan/rapikan SidebarMsg/ExtensionMsg (boleh nested enum agar tidak makin gemuk).

### 8.1 Command & open surface
- ExtensionCommandInvoked { extension_id, command_id, args? }
- ExtensionViewOpenRequested { extension_id, view_id, placement_hint? }
- ExtensionViewCloseRequested { key }
- ExtensionViewLoaded { op, key, result: Result<UiTree, String> }
- ExtensionViewEvent { key, event: UiEvent }
- ExtensionViewActionResult { op, key, result: Result<Vec<UiAction>, String> }

### 8.2 Settings
- ExtensionSettingsSectionOpened { extension_id, page_id? }
- ExtensionSettingChanged { extension_id, key, value } (sudah ada)
- ExtensionSettingsViewEvent { key, event } (reuse view event)

### 8.3 Window (P2)
- ExtensionWindowOpenRequested { extension_id, view_id }
- ExtensionWindowOpened { window_id, key }
- ExtensionWindowClosed { window_id }
- WindowEvent(window_id, ...) routing ke extension view.

### 8.4 Flow buka main tab (contoh)
1. User klik menu "Open Request Linter".
2. UI kirim ExtensionCommandInvoked.
3. Handler resolve command -> view contribution (main_tab).
4. Cek permission/health/quarantine/enabled.
5. Set OpenViewState { loading: true, op }.
6. Task::perform(spawn_blocking(load manifest+wasm+render_view))).
7. Hasil -> ExtensionViewLoaded; abaikan jika stale.
8. Render tab di main area.
9. User klik button di UiTree -> ExtensionViewEvent.
10. Background call handle_event -> actions -> host apply actions.

Semua langkah berat (load wasm, render, handle_event) async.

---

## 9. UI/UX Design

### 9.1 Entry points
- **Command palette**: semua contributed commands.
- **Sidebar Extensions**: tombol "Open" / daftar views.
- **Context menu** (request/collection/response): menu contributions.
- **Settings**: section "Extensions" + per-extension settings page.
- **Tab bar / main area**: extension main tab punya icon + title + close.

### 9.2 Host chrome
Host menggambar frame, extension menggambar isi:
- header (title, extension name, reload, close)
- loading skeleton
- error state + tombol reload / disable / view logs
- quarantine/safe mode notice

Extension hanya isi body via UiTree.

### 9.3 UiTree yang perlu didukung (bertahap)
Sudah ada basis. Standarkan node:
- layout: column, ow, scroll, container, divider, spacer
- content: 	ext, markdown (aman/sanitized subset), icon, adge
- input: utton, 	ext_input, checkbox, select, 	oggle
- data: list, 	able sederhana (opsional)
- meta: id, ction, alue, enabled, width/height hint (terbatas)

Jangan dukung arbitrary HTML/script.

### 9.4 Settings integration
- Settings sederhana: pakai [[settings]] deklaratif (sudah ada).
- Settings kompleks: [[settings_pages]] menunjuk view placement settings; host render di Settings page.
- Nilai setting disimpan per extension id + key (extension_ui.settings[ext_id][key]), dipersist.

---

## 10. Keamanan & Isolasi

1. **WASM sandbox**: no WASI, no direct FS/network; host API only.
2. **Permission gate**: manifest declare + user grant + runtime check.
3. **Scope**: collection/network/storage/variables sesuai allowlist/scope.
4. **Budget**: fuel, memory, host call count/bytes, timeout.
5. **Crash/quarantine**: failure counter; auto-disable/quarantine setelah threshold.
6. **UI safety**: UiTree whitelist node/props; text escaped; URL open harus policy.
7. **No secret leak**: variables redacted seperti auth host ({{redacted}}).
8. **Signed/trusted supply chain** (target): checksum wajib, signature verified untuk official store.

---

## 11. Perubahan Kode (file/module plan)

### 11.1 crates/nyawit-extensions
- manifest.rs
  - extend ViewPlacement, ContributedView/Command/Setting
  - tambah ContributedMenu, ContributedSettingsPage, Activation
  - validasi baru
- permission.rs
  - tambah UiSettings, UiWindow (jika dipakai)
  - update matrix
- component_host.rs / WIT
  - tambah world/interface v0.4 (atau extend v0.3 kompatibel) untuk view context + actions
  - adapter kompatibilitas v0.2/v0.3
- lib.rs exports
- tests: manifest parse/validate, permission matrix, view action validation

### 11.2 src/state
- tambah src/state/extensions.rs (ExtensionsState, OpenViewState, ViewKey, PendingExtOp)
- pindahkan/kelompokkan field dari AppState/SidebarState

### 11.3 src/message.rs
- tambah ExtensionMsg nested enum atau tambah SidebarMsg::Extension(...)
- event/action/result messages
- settings page open message

### 11.4 src/app/update/sidebar/extensions/ (refactor dari 1 file)
- mod.rs dispatch
- catalog.rs, install.rs, local.rs, untime.rs, commands.rs, settings.rs, econcile.rs
- untime.rs: open/render/event/close view (async + stale guard)

### 11.5 src/app/update/mod.rs / src/app/mod.rs
- route extension command/view/window events
- tambahkan reconcile saat install/enable/disable/remove/startup

### 11.6 src/ui
- src/ui/sidebar/extensions/* tetap untuk manage extensions
- src/ui/extensions/ (baru) untuk render host surface:
  - iew_host.rs (render UiTree + emit event)
  - main_tab.rs
  - dialog.rs
  - settings_page.rs
- src/ui/settings/mod.rs: tambah section/page extension dinamis
- command palette/menu integrasi contributions

### 11.7 Persistensi
Simpan di extensions-ui.json / state app:
- pilihan aktif (theme/icon/style/slot/snippet/auth)
- setting values per extension
- open views terakhir (opsional)
- granted permissions/installed registry (sudah ada)

---

## 12. Rencana Implementasi Bertahap

### Phase 0 — Fondasi (refactor, no behavior change)
- Pecah extensions.rs jadi modul.
- Buat ExtensionsState + econcile_extensions().
- Tambah stale-op guard untuk semua async extension ops.
- Semua load/read wasm/manifest berat via spawn_blocking.

**Done ketika:** tests extension existing tetap hijau.

### Phase 1 — Contribution model deklaratif
- Extend manifest: commands/views/menus/settings_pages/activation.
- Validasi + parsing + tests.
- Reconcile membangun registry contributions.

**Done ketika:** manifest v0.4 dengan views/commands/settings_pages tervalidasi.

### Phase 2 — Main tab / layar sendiri (P0 utama)
- Implement surface main_tab.
- Command "Open" membuka tab extension.
- Host render UiTree, kirim event, apply action.
- Close/reload/error/loading state.

**Done ketika:** extension UI bisa buka layar sendiri di area utama.

### Phase 3 — Settings integration
- Settings deklaratif sudah ada; rapikan per-extension section.
- Tambah settings placement/view (custom settings page).
- Persist setting values, kirim ke extension context.

**Done ketika:** extension bisa muncul dan berinteraksi di Settings.

### Phase 4 — Sidebar/panel/dialog polish
- Satukan sidebar/panel/dialog ke runtime surface yang sama.
- Deep-link dari command/menu/context.

**Done ketika:** satu runtime path untuk semua in-app surfaces.

### Phase 5 — OS window (opsional)
- Tambah window placement + permission ui.window.
- Iced multi-window manager (window::Id -> OpenViewState).
- Lifecycle close/focus/reopen.

**Done ketika:** extension bisa buka window terpisah aman.

### Phase 6 — Ekosistem/devtools
- 
yawit-ext dev/validate/pack/publish
- template "ui view", "settings page", "request hook"
- docs + contoh
- store trust enforcement (checksum/signature)

---

## 13. Test Plan

### Unit (nyawit-extensions)
- parse/validate manifest v0.4 contributions
- invalid placement/menu/command ref ditolak
- permission matrix (ui.settings, ui.window)
- UiAction whitelist/limits
- backward compat v0.2/v0.3

### App/state tests
- reconcile saat install/disable/uninstall/update
- stale async result tidak override state baru
- open view gagal -> error state, tidak crash
- quarantine setelah failure threshold

### UI/update tests (nyawit bin)
- command membuka main tab extension
- event click/input mengubah UiTree
- settings page extension muncul dan simpan setting
- permission denied action ditolak dengan toast/log
- extension disable menutup view/contribution terkait

### Manual smoke
- install local extension contoh
- buka dari sidebar, command, settings
- reload extension dev watcher
- error/quarantine/safe mode

---

## 14. Keputusan Desain yang Disarankan

1. **Mulai dari main_tab + settings + dialog**, bukan OS window dulu.
2. **Declarative-first** (manifest + UiTree), bukan scripting bebas.
3. **Satu runtime path** untuk semua view surface (beda placement, engine sama).
4. **Permission & sandbox tetap ketat**; fleksibilitas datang dari extension points, bukan dari akses internal.
5. **Async + stale guard wajib** untuk semua operasi extension.

---

## 15. Status Implementasi (per commit terbaru)

| Phase | Status | Catatan |
|---|---|---|
| Phase 0 — Fondasi | Selesai | `extensions/` terpecah (`catalog`, `data`, `install`, `runtime`, `local`, `settings`, `confirm`, `maintenance`, `mod.rs`), `reconcile()` terpusat, `ExtensionOpTracker` (`src/state/extensions.rs`) dengan `op_seq` stale-op guard, loading & error state per view. |
| Phase 1 — Contribution model | Selesai | `ViewPlacement` (`Sidebar`, `Panel`, `Tab`, `Dialog`, `Settings`, `Window`), `ContributedView`, `ContributedCommand`, `ContributedMenu`, `ContributedSettingsPage`, `Activation`, validasi matrix `ui.panel`/`ui.settings`/`ui.window`. |
| Phase 2 — Main tab / layar sendiri | Selesai | Multi-tab `extension_workspace_tabs`, tab strip, `render_surface_body` (loading + error recovery Reload/Disable/Report bug), `UiTree` + widget `input` interaktif, resolve `views.command`. |
| Phase 3 — Settings integration | Selesai | Halaman `Settings → Extensions` merender `[[settings_pages]]` & `ViewPlacement::Settings` secara **inline** dengan Refresh/Close/loading/error dan enforcement `Permission::UiSettings`. |
| Phase 4 — Sidebar/panel/dialog polish | Selesai | `ExtensionUiOpen`/`ExtensionUiEvent` dipersatukan ke `V04Extension` (`render_surface`/`handle_ui_event` dengan `host-context` & `list<ui-action>`, fallback `ui-extension`), enforcement `ui.panel`, modal dialog via `app/modal.rs` + `layout/mod.rs`. |
| Phase 5 — OS window (`window`) | Selesai | `iced::daemon` multi-window manager, gated `Permission::UiWindow`, `gain_focus` saat reopen, shared `render_surface_body`. |
| Phase 6 — Ekosistem/devtools & trust | Selesai | `nyawit-ext-cli` template UI v0.4 lengkap, multi-folder `DevWatcher`, `CrashGuard`, `quarantine`, `verify_plan_trust` (SHA-256 + Ed25519 + revocation + audit), dan `example_auth.wasm` v0.4.0 component nyata. |

