# Analisis Kesenjangan Ekstensi: Menuju Kapabilitas Setara VS Code

Dokumen ini merangkum **apa yang sudah ada**, **bug kritis yang harus dibereskan**, dan **apa saja yang masih kurang / perlu ditambahkan** agar sistem ekstensi di Nyawit API bisa bekerja sekuat ekstensi VS Code.

- **Basis analisis:** codebase hingga commit `711446b` (`crates/nyawit-extensions`, `src/app/`, `src/ui/sidebar/extensions.rs`).
- **Dokumen terkait:** [EXTENSION-STANDARD.md](EXTENSION-STANDARD.md), [EXTENSIONS-WASM-PLAN.md](EXTENSIONS-WASM-PLAN.md).

---

## 1. Ringkasan Eksekutif

Target paling realistis dan tepat untuk project ini bukan *mengkloning Electron/Node.js/Webview milik VS Code*, melainkan:

> **Sekuat VS Code secara *fitur & ekosistem*, seaman dan seringan Zed secara *arsitektur*.**

Dengan stack **Rust + Iced + Wasmtime**, Nyawit API **sangat mampu** menyamai hampir semua kapabilitas ekstensi VS Code di ranah API client (tema, ikon, snippet, command, menu, keybinding, settings form, auth, transform, validator, importer/exporter, codegen, dynamic variable, webhook/integrasi, panel/tab/dialog/status bar custom, hingga protokol baru).

Perbedaan yang memang *disengaja* adalah:
1. Ekstensi berjalan di **sandbox WASM** (*capability-based*), bukan proses Node.js dengan akses OS bebas.
2. UI custom menggunakan **pohon komponen deklaratif** yang dirender oleh Iced, bukan Webview HTML/CSS/JS bebas.

---

## 2. Status Implementasi Saat Ini

### 2.1 Yang sudah ada & solid
- **Fondasi crate `nyawit-extensions`:**
  - `manifest.rs`: parser & validator `extension.toml` (`deny_unknown_fields`, validasi id, SPDX license, matriks *kind-permission*, kompatibilitas `api-version`).
  - `permission.rs`: kosakata izin (`collections.read`, `collections.write`, `network`, `variables.read`, `ui.panel`, `ui.component`, `auth.sign`).
  - `host.rs`: sandbox Wasmtime (tanpa WASI, binary `\0asm` saja, batas modul 8 MB, memori 64 MB, `DEFAULT_FUEL = 10_000_000`, satu import `env.get_variable`, tipe `Variables` secara struktural tidak menyimpan nilai secret).
  - `redact_sign_request()` & `scrub_secret()`: redaksi header kredensial, query/fragment token, URL userinfo, serta nilai secret multi-encoding. Validasi header balik menolak framing/hop-by-hop headers, CRLF, `{{redacted}}`, dan `{{variable}}` placeholder baru di `src/app/request_ops.rs`.
  - `store.rs` & `installed.rs`: model marketplace murni (`StoreRegistry`, `Catalog`, `CatalogCache`, `InstalledRegistry`, `InstallPlan` → `approve()` → `ApprovedInstall`, pin, rollback, safe mode).
  - `wit/since_v0.1.0/nyawit.wit`: dokumentasi kontrak antarmuka `auth-extension`.
- **UI & alur konfirmasi (`src/app/update/sidebar/extensions.rs`, `src/ui/sidebar/extensions.rs`):**
  - Panel `Extensions` terpisah dengan tab `Installed`, `Marketplace`, dan `Stores`.
  - Konfirmasi eksklusif (menolak mutasi lain saat dialog terbuka) dengan verifikasi ulang *snapshot* plan/record sebelum menerapkan perubahan.
- **Integrasi runtime aktif:**
  - Baru satu ekstensi yang benar-benar berjalan: `nyawit.example-auth`, dan hanya pada pengiriman request dari tab GUI (`src/app/request_ops.rs`).

### 2.2 Celah utama secara garis besar
- Host WASM masih **core-WASM manual** (`alloc`/`i64` packed ptr+len + JSON), belum memakai **WASM Component Model (WIT)**.
- Baru ada **1 hook** (`sign_request`); 12 dari 13 `ExtensionKind` belum punya runtime/loader di host.
- Siklus download/verifikasi/install/uninstall belum sinkron, belum memverifikasi tanda tangan Ed25519, dan belum aman terhadap arsip tar berbahaya.
- Belum ada *contribution points*, *activation events*, *declarative UI renderer* di Iced, *extension storage*, *HTTP host API berizin*, *SDK*, maupun *CLI developer*.

---

## 3. Bug & Celah Kritis yang Harus Dibereskan Dulu

Sebelum memperluas kapabilitas ke level VS Code, masalah berikut pada kode saat ini perlu diselesaikan terlebih dahulu:

| # | Lokasi | Masalah | Dampak |
|---|---|---|---|
| 1 | `crates/nyawit-extensions/src/registry.rs` (`DEFAULT_EXTENSION_IDS`), `src/app/update/sidebar/extensions.rs` (`defaults_ready`), `src/ui/sidebar/extensions.rs` (`ExtUiState::sanitized`) | `nyawit.example-auth` diunduh otomatis dan langsung didaftarkan dengan `enabled: true` + `granted_permissions: manifest.permissions` (bypass konfirmasi user), tanpa `checksum_sha256`, muncul ganda di tab Installed, lalu dibuang oleh `sanitized()` saat restart. | Melanggar prinsip *"declaring is not granting"*, state tidak konsisten antar restart. |
| 2 | `src/app/update/sidebar/extensions.rs` (`confirm`) | `apply_confirmed()` mencatat ekstensi sebagai terpasang *sebelum* download selesai. Download dijalankan lewat `std::thread::spawn` lepas; jika gagal hanya masuk `log::warn!`. Notifikasi masih menulis *"download not connected yet"*. | UI menampilkan status palsu jika download/checksum gagal. |
| 3 | `src/app/update/sidebar/extensions.rs` (`ExtConfirm::Uninstall`) | Uninstall hanya menghapus record di memory/session; direktori `data_dir/extensions/<id>` di disk tidak dihapus. | Sisa file/artefak menumpuk di disk. |
| 4 | `crates/nyawit-extensions/src/registry.rs` (`install_package_bytes`) | Tidak mengecek `entry.header().entry_type()`. Entri direktori di `.tar.gz` dipaksa lewat `File::create(&out)`; prefix `./` ditolak sebagai `Component::CurDir`. | Ekstraksi arsip standar (`tar -czf`) bisa gagal atau rusak. |
| 5 | `crates/nyawit-extensions/src/registry.rs` (`install_package_bytes`, `install_catalog_release`) | Tidak memverifikasi **signature Ed25519**, padahal `store.rs` mewajibkannya untuk store resmi & publisher terverifikasi. | Perlindungan integritas baru sebatas SHA-256 katalog, belum anti-tampering berbasis kunci publik. |
| 6 | `crates/nyawit-extensions/src/registry.rs` (`install_package_bytes`) | Manifest hasil ekstraksi hanya dicek `manifest.id == expected_id`. Tidak dicek apakah `manifest.version` dan `manifest.permissions` cocok dengan `CatalogVersion` / `InstallPlan` yang disetujui user. | Paket bisa membawa versi atau permission berbeda dari yang tampil di dialog izin. |
| 7 | `crates/nyawit-extensions/src/registry.rs` (`parse_registry_catalog`) | `filter_map(\|p\| p.as_str().and_then(\|s\| s.parse().ok()))` diam-diam membuang permission asing/masa depan. | Katalog bisa tampak meminta izin lebih sedikit daripada sebenarnya. |
| 8 | `crates/nyawit-extensions/src/registry.rs` (`fetch`, `install_package_bytes`) | Tidak ada batas ukuran download (`read_to_end`), batas ukuran ekstraksi, maupun batas jumlah file. `expected_id` tidak divalidasi `valid_extension_id()` sebelum dipakai membentuk path. | Risiko zip bomb / DoS dan path edge case. |
| 9 | `crates/nyawit-extensions/src/registry.rs` (`install_package_bytes`) | `remove_dir_all(&target)` dipanggil sebelum `rename(&staging, &target)`. | Jika `rename` gagal, versi lama yang sehat ikut hilang. |
| 10 | `crates/nyawit-extensions/src/registry.rs` (`fetch`, `download_and_install`) | Pemanggil langsung `download_and_install()` tidak melewati `normalise_url()`, tidak membatasi redirect ke HTTPS, dan membuat `ureq::Agent` baru per request. | Potensi downgrade HTTP / bypass validasi URL. |
| 11 | `src/app/update/sidebar/extensions.rs` (`defaults_task`) | Jika default ke-3 gagal diunduh, default ke-1 dan ke-2 tetap tertinggal di disk tanpa tercatat di `extension_ui.installed`. | State disk dan registry tidak sinkron. |
| 12 | `src/ui/sidebar/extensions.rs` | `ExtUiState::Serialize` tidak menyimpan `catalogs` dan `sanitized()` meresetnya. | Mode offline katalog tidak bertahan lintas restart. |
| 13 | `src/ui/sidebar/extensions.rs` | Komentar/dokumen/label UI masih menyebut `catalog_extensions()`, *labelled sample*, dan *download not connected yet*. File juga sudah ~3.600 baris. | Membingungkan kontributor dan sulit dirawat. |

---

## 4. Matriks Kesenjangan: VS Code vs Nyawit API

| Area Kapabilitas | VS Code | Nyawit API Saat Ini | Yang Perlu Ditambahkan |
|---|---|---|---|
| **Model Runtime & ABI** | Node.js Extension Host, API JS/TS kaya | Core-WASM manual (`alloc` + JSON) untuk 1 ekstensi contoh | `wasmtime::component` + `wasmtime-wasi` terbatas, WIT berversi per kategori (`since_v0.2.0`, dst.), loader dinamis dari disk dengan cache modul terkompilasi per `(id, version, grant)` |
| **Activation Events** | Lazy activation (`onCommand`, `onView`, `onLanguage`, `onStartupFinished`, dll.) | Tidak ada; hanya check flag `example_auth_enabled` | Tabel `activation-events` di manifest + `ExtensionHost` manager untuk *lazy load* hanya saat event/hook dibutuhkan |
| **Contribution Points (Statis)** | `package.json`: commands, menus, views, keybindings, themes, icons, snippets, settings | Tidak ada di `extension.toml` | Tambahkan bagian deklaratif `[[commands]]`, `[[menus]]`, `[[keybindings]]`, `[[views]]`, `[settings]`, `[themes]`, `[icons]`, `[snippets]` di `extension.toml` (dibaca tanpa menjalankan WASM) |
| **Theme, Icons, Snippets** | Data pack langsung aktif & bisa di-switch | Belum dikonsumsi oleh aplikasi | Parser & loader tema (token warna/font), icon pack (SVG ter-tint tema), snippet/template request & script ke Command Palette / menu New |
| **Commands & Menus** | Command Palette, context menu, toolbar, menu bar | Hardcoded di `src/ui/command_palette/commands.rs` | Registry perintah dinamis (built-in + ekstensi), injeksi item context menu (collection, folder, request, tab) & toolbar |
| **Keybindings** | Shortcut kustom yang bisa di-override user | Hardcoded | Registry keybinding ekstensi + deteksi konflik & override oleh user |
| **Settings per Ekstensi** | JSON schema di manifest → UI Settings otomatis | Belum ada | Skema konfigurasi deklaratif (`string`, `bool`, `number`, `select`, `secret-ref`) + renderer form otomatis di halaman detail ekstensi / Settings + persistensi per ekstensi |
| **Hook Lifecycle & Cakupan Surface** | Event global di seluruh aplikasi | Hanya `sign_request` di tab GUI (`request_ops.rs`) | Sambungkan ekstensi ke **semua surface**: GUI tab, Collection Runner, CLI (`nyawit-cli`), dan (jika kebijakan mengizinkan) protokol non-HTTP; tambahkan hook `on_before_send`, `on_after_response`, `on_request_finished`, `on_run_finished`, `on_collection_opened` |
| **Kategori Fungsional (Domain API Client)** | Bahasa, formatter, linter, debugger, SCM, task | Hanya `auth` (contoh) | Implementasi host hook untuk: `dynamic-variable`, `transform` (req/res), `validator`/assertion, `importer`, `exporter`, `codegen`, `integration`, `protocol`, `component` |
| **UI Custom (Panel, Tab, Dialog, Status Bar)** | TreeView, StatusBarItem, QuickPick, InputBox, Webview (HTML/CSS/JS) | Tidak ada | **Declarative UI Engine di atas Iced**: widget tree (`column`, `row`, `text`, `button`, `input`, `select`, `table`, `tree`, `tabs`, `badge`, `progress`, `dialog`) + event dispatch balik ke guest + API `status-bar`, `toast/notification`, `quick-pick`, `input-box`, `confirm-dialog` |
| **Host API Kemampuan Eksternal** | `fs`, `http`, `env`, `child_process`, `clipboard`, `secretStorage`, `globalState` | Hanya `env.get_variable` (non-secret) | Host API berizin: `storage` (KV terisolasi per ekstensi), `http` (dengan **allowlist domain/host**), `collections.read/write` (scoped), `notifications`, `clipboard` (izin eksplisit), `log`/diagnostic channel |
| **Eksekusi Eksternal (ala LSP / Task)** | Ekstensi bisa spawn CLI/binary/LSP lokal | Tidak ada (WASM murni) | *Opsional, tahap akhir:* mekanisme **sidecar process opt-in** (stdio JSON-RPC dengan izin eksplisit) untuk alat berat/CLI/SDK native tanpa melemahkan sandbox WASM |
| **Marketplace, Trust & Safe Mode** | Verifikasi publisher, auto-update, offline, disable/enable, safe mode | Model core sudah ada, tetapi belum terhubung penuh | Verifikasi Ed25519 nyata dengan pinned root/key rotation, persistensi `CatalogCache` offline, fetch katalog *custom stores*, sambungkan `safe_mode` & `effective_enabled()` ke UI + runtime, laporan bug/audit log ekstensi |
| **Isolasi Fault & Observability** | Extension Host crash tidak menjatuhkan editor, Output Channel, profiler CPU | Trap fuel per panggilan | Output/Log panel khusus per ekstensi, circuit breaker (auto-disable sementara jika berulang crash/timeout), statistik penggunaan fuel/memori |
| **Developer Experience (DX)** | Yeoman/Template, TypeScript SDK, `vsce`, F5 Extension Development Host, hot reload | Hanya `examples/extensions/example-auth` manual | Crate SDK (`nyawit-extension-api`), CLI resmi (`nyawit-ext-cli`: `new`, `build`, `validate`, `package`, `sign`, `publish`), mode **Load Local Folder + Hot Reload**, dan dokumentasi API lengkap |

---

## 5. Rincian Teknis Apa yang Perlu Ditambahkan

### 5.1 Arsitektur Runtime Baru (`ExtensionHost`)
Saat ini `builtin::example_auth_extension()` hanya men-cache satu modul hard-coded. Perlu dibuat **runtime manajer** di `crates/nyawit-extensions` (atau modul host di app) yang menangani:
- **Registry modul terkompilasi** (`HashMap<(String, Version), Arc<CompiledExtension>>`) — tidak kompilasi ulang tiap request.
- **Instansiasi per panggilan / per panel** dengan `StoreLimits`, fuel budget, dan timeout dinding (*wall-clock* epoch interruption Wasmtime).
- **Status hidup tiap ekstensi:** `Disabled` | `Installed` | `Loaded` | `Failed(reason)` | `SuspendedBySafeMode`.
- **Pemeriksaan grant & safe mode terpusat:** satu fungsi gerbang (`can_run(id, permission)`) yang dipakai GUI, Runner, dan CLI.
- **Circuit breaker:** jika ekstensi trap/timeout N kali berturut-turut, tandai `Failed` dan beri notifikasi ke user.

### 5.2 Perluasan `extension.toml` (Contribution Points)
Meniru bagian `contributes` di `package.json` VS Code tanpa perlu menjalankan WASM saat startup:

```toml
# Contoh arah perluasan skema (draft)
activation-events = [
  "on-command:acme.sync",
  "on-view:acme.panel",
  "on-auth:acme.hmac",
]

[[commands]]
id = "acme.sync"
title = "Acme: Sync Collection"
category = "Acme"

[[menus.request-context]]
command = "acme.sync"
when = "request.protocol == 'http'"

[[keybindings]]
command = "acme.sync"
key = "ctrl+shift+y"

[[views.sidebar]]
id = "acme.panel"
title = "Acme Tools"
icon = "icons/acme.svg"

[[views.response-tab]]
id = "acme.preview"
title = "Acme Preview"

[[settings]]
key = "endpoint"
type = "string"
title = "Endpoint URL"
default = "https://api.example.com"

[network]
allowed-hosts = ["api.example.com", "hooks.slack.com"]
```

### 5.3 Evolusi Kontrak WIT (Component Model)
Pindahkan kontrak dari core-WASM `i32`/`i64` JSON ke `wasmtime::component`:
- `wit/since_v0.2.0/host.wit` — interface host yang di-import guest:
  - `variables` (`get-non-secret`)
  - `storage` (`get`, `set`, `delete`, `list-keys` — terisolasi per id ekstensi)
  - `http` (`fetch` — hanya ke `allowed-hosts` yang disetujui user, tanpa membawa secret kecuali via placeholder `{{secret}}` yang disubstitusi host saat kirim)
  - `collections` (`list`, `get-request`, `update-request` — scoped per izin & audit log)
  - `ui` (`notify`, `set-status-bar`, `prompt-input`, `quick-pick`, `confirm`)
  - `logger` (`trace`, `info`, `warn`, `error` → Output Channel ekstensi)
- `wit/since_v0.2.0/extensions.wit` — world/export per jenis:
  - `auth-extension` (`auth-fields`, `sign-request`)
  - `dynamic-variable-extension` (`resolve`)
  - `transform-extension` (`transform-request`, `transform-response`, `validate`)
  - `importer-extension` / `exporter-extension`
  - `codegen-extension`
  - `ui-extension` (`render-view`, `on-ui-event`)
  - `command-extension` (`on-command`)
  - `event-extension` (`on-request-finished`, `on-run-finished`)
  - `protocol-extension` (`send`)

### 5.4 Declarative UI Engine di Atas Iced
Agar UI ekstensi bisa bekerja seperti TreeView/Panel/Custom Tab/Dialog VS Code tanpa Webview:
- Definisikan enum serializable/WIT `UiNode`:
  `Column`, `Row`, `Text`, `Heading`, `Badge`, `Button`, `TextInput`, `Checkbox`, `Select`, `Table`, `Tree`, `Tabs`, `Divider`, `Spacer`, `Scroll`, `Progress`, `CodeBlock`, `Empty`.
- Setiap widget interaktif punya `action_id` (dan payload ringan) yang diteruskan oleh Iced ke `on_ui_event(view_id, event)`.
- Batasi kedalaman pohon, jumlah node, dan frekuensi re-render agar ekstensi bug tidak membekukan UI aplikasi.
- Jika ekstensi gagal saat `render_view`, tampilkan fallback error card di panel tersebut (beserta tombol *Disable* dan *Open Log*), bukan panic.

### 5.5 Keamanan & Trust Pipeline
- **Verifikasi Ed25519 end-to-end** di `registry.rs` dengan daftar kunci publik resmi yang di-embed (plus dukungan rotasi `key_id`).
- **Tar hardening:** validasi `valid_extension_id`, tangani `Directory` & `Regular`, tolak `Symlink`/`HardLink`/`Fifo`/device, normalisasi atau tolak `CurDir`/`ParentDir`, cap ukuran download, cap total ukuran ekstraksi, cap jumlah file.
- **Kesesuaian manifest–plan:** wajib cek `manifest.id`, `manifest.version`, `manifest.api_version`, dan `manifest.permissions` sama persis dengan `InstallPlan` yang disetujui user sebelum commit instalasi.
- **Swap atomik:** ekstrak ke `.staging` → rename `target` ke `.bak` → rename `.staging` ke `target` → hapus `.bak` (rollback otomatis jika gagal).
- **Scoped secret handling untuk `http` host API:** jika ekstensi perlu memanggil API eksternal dengan secret, secret tetap tidak masuk memori guest (pola placeholder `{{secret}}` hanya untuk host yang explicitly diizinkan user).
- **Audit log terpusat:** setiap mutasi collection/workspace oleh ekstensi dicatat dengan aktor `ext:<id>` (selaras model audit MCP).

### 5.6 Ekosistem Developer (SDK & CLI)
- **`crates/nyawit-extension-api`:** SDK Rust untuk guest (trait `Extension` dengan default impl kosong, builder UI deklaratif, macro `register_extension!`).
- **`nyawit-ext-cli`:**
  - `new` (scaffold tema / auth / ui / integration)
  - `build` (compile ke `wasm32-wasip2`, validasi ukuran & manifest)
  - `validate` (uji kontrak, kind-permission matrix, skema contribution)
  - `package` (buat `.nyawit-ext` + hitung SHA-256)
  - `sign` (tanda tangan Ed25519 untuk publisher/registry)
- **Developer Mode di aplikasi:** tombol *Load Local Extension* + *Reload* / *file watcher* sehingga pembuat ekstensi bisa iterasi tanpa restart aplikasi.

---

## 6. Batas yang Disengaja (Trade-off)

Agar project tetap ringan, aman, dan sesuai arsitektur:
1. **Tidak mengadopsi Webview/Chromium bebas** hanya demi menyamai HTML/JS Webview VS Code (menghindari lonjakan RAM, ukuran binary, dan celah keamanan).
2. **Tetap memisahkan scripting dan ekstensi:**
   - Script per-request (`bru.*`) tetap memakai `rquickjs` di `nyawit-script`.
   - Ekstensi terpasang tetap memakai **WASM** agar izin, isolasi, dan versinya ketat.
3. **Akses proses native/OS bebas tetap ditutup** di sandbox default. Jika benar-benar dibutuhkan untuk LSP/CLI lokal, gunakan mekanisme **sidecar stdio/JSON-RPC opt-in** terpisah dengan peringatan izin eksplisit.

---

## 7. Peta Jalan Implementasi Bertahap

### Fase 0 — Perkeras Fondasi Saat Ini (Wajib Dulu)
- [ ] Perbaiki alur install async: download + verifikasi dulu di background task, baru panggil `apply_confirmed` (simpan `checksum_sha256` & `installed_at_unix`).
- [ ] Hapus direktori `data_dir/extensions/<id>` saat uninstall.
- [ ] Hentikan auto-grant `nyawit.example-auth` di `defaults_ready()` dan hilangkan duplikasi dengan `builtin` / `sanitized()`.
- [ ] Keraskan `registry.rs`: tar `entry_type`, batas ukuran/jumlah file, `valid_extension_id`, reject unknown permissions, cocokkan manifest vs `InstallPlan`, atomic swap, dan verifikasi Ed25519.
- [ ] Persist `CatalogCache` untuk offline browsing & perbarui teks/komentar usang di `src/ui/sidebar/extensions.rs` (sekaligus pecah file 3.600 baris jadi modul-modul kecil).
- [ ] Sambungkan `InstalledRegistry::safe_mode` & `effective_enabled()` ke UI dan runtime.
- [ ] Tambah unit/integration test untuk semua skenario kegagalan download, tar directory/symlink, manifest mismatch, dan signature invalid.

### Fase 1 — Ekstensi Data Aktif & Multi-Surface
- [ ] Konsumsi payload **tema**, **ikon pack (SVG)**, dan **snippets/templates** dari `data_dir/extensions/<id>`.
- [ ] Buat `ExtensionHost` manager (multi-ekstensi, lazy load, cache modul, status & circuit breaker).
- [ ] Sambungkan `auth` extension ke **Runner** dan **CLI** (selain tab GUI).
- [ ] Aktifkan fetch katalog untuk **custom stores**.

### Fase 2 — WASM Component Model & SDK/CLI
- [ ] Migrasi host dari core-WASM manual ke `wasmtime::component` + WIT `since_v0.2.0` (tetap dukung `v0.1.0` sementara).
- [ ] Terbitkan `crates/nyawit-extension-api` + `nyawit-ext-cli`.
- [ ] Tambah *Local Extension Developer Mode* (load folder + reload).
- [ ] Implementasikan hook non-UI: `dynamic-variable`, `transform`, `validator`, `importer`, `exporter`, `codegen`.

### Fase 3 — Contribution Points & Host API Lengkap
- [ ] Perluas `extension.toml` untuk `commands`, `menus`, `keybindings`, `settings`, `activation-events`, `network.allowed-hosts`.
- [ ] Render form **settings** otomatis dari skema manifest.
- [ ] Tambahkan host API berizin: `storage` (KV per ekstensi), `http` (allowlist domain), `collections.read/write` (scoped + audit log), `logger` (Output Channel ekstensi), `notifications`, `events`.
- [ ] Sambungkan `integration` & lifecycle hooks (`on_request_finished`, `on_run_finished`).

### Fase 4 — Declarative UI Engine (Setara Panel/Tab/Dialog VS Code)
- [ ] Bangun renderer `UiNode` di atas Iced (dengan batas node/kedalaman & fallback error boundary).
- [ ] Buka slot kontribusi: sidebar panel, request tab, response tab, toolbar, status bar item, context menu, dan modal/dialog form.
- [ ] Tambah API interaksi cepat: `quick-pick`, `input-box`, `confirm-dialog`.

### Fase 5 — Ekstensi Tingkat Lanjut
- [ ] Dukungan `protocol` custom & (jika fitur mock dibuka) mock handler.
- [ ] Registry komponen & theming komponen custom (`ExtensionKind::Component`).
- [ ] *Opsional:* sidecar process (stdio JSON-RPC opt-in) untuk tool berat / integrasi native / LSP-style.

---

## 8. Referensi File Kunci di Repository

- [crates/nyawit-extensions/src/lib.rs](../crates/nyawit-extensions/src/lib.rs) — surface publik crate ekstensi.
- [crates/nyawit-extensions/src/host.rs](../crates/nyawit-extensions/src/host.rs) — host WASM, redaksi, dan validasi header.
- [crates/nyawit-extensions/src/manifest.rs](../crates/nyawit-extensions/src/manifest.rs) — skema `extension.toml` dan matriks *kind-permission*.
- [crates/nyawit-extensions/src/registry.rs](../crates/nyawit-extensions/src/registry.rs) — fetch katalog, download, dan ekstraksi paket.
- [crates/nyawit-extensions/src/store.rs](../crates/nyawit-extensions/src/store.rs) — model store, katalog, checksum, dan signature.
- [crates/nyawit-extensions/src/installed.rs](../crates/nyawit-extensions/src/installed.rs) — lifecycle install, pin, rollback, dan safe mode.
- [crates/nyawit-extensions/wit/since_v0.1.0/nyawit.wit](../crates/nyawit-extensions/wit/since_v0.1.0/nyawit.wit) — kontrak WIT saat ini.
- [src/app/request_ops.rs](../src/app/request_ops.rs) — satu-satunya titik eksekusi runtime (`apply_example_auth`).
- [src/app/update/sidebar/extensions.rs](../src/app/update/sidebar/extensions.rs) — handler aksi panel, download default, dan konfirmasi.
- [src/ui/sidebar/extensions.rs](../src/ui/sidebar/extensions.rs) — state, persistensi session, list view, dan detail view panel Extensions.
