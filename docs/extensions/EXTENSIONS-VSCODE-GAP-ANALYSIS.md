# Analisis Kesenjangan Ekstensi: Menuju Kapabilitas Setara VS Code

> **Catatan keputusan (2026-12-25): SDK ekstensi dibatalkan.** Pemilik
> proyek memutuskan tanpa SDK sama sekali: stub `crates/nyawit-extension-api`
> dan contoh yang bergantung padanya sudah dihapus. Kontraknya WIT terbuka
> + CLI packaging/validator; lihat `EXTENSION-STANDARD.md` §6 dan §13.
> Sebutan SDK di dokumen historis ini bukan rencana aktif.

Dokumen ini merangkum **apa yang sudah beres setelah update terbaru**, **temuan/bug yang masih belum memenuhi syarat**, dan **apa saja yang masih kurang / perlu ditambahkan** agar sistem ekstensi di Nyawit API bisa bekerja sekuat ekstensi VS Code.

- **Basis analisis:** codebase hingga commit `2db42e3` (termasuk `5c70cc7` dan `20c5152`).
- **Dokumen terkait:** [EXTENSION-STANDARD.md](EXTENSION-STANDARD.md), [EXTENSIONS-WASM-PLAN.md](EXTENSIONS-WASM-PLAN.md), [EXTENSIONS-ZED-CASE-AUDIT.md](EXTENSIONS-ZED-CASE-AUDIT.md).

---

## 1. Ringkasan Eksekutif

Target paling realistis dan tepat untuk project ini bukan *mengkloning Electron/Node.js/Webview milik VS Code*, melainkan:

> **Sekuat VS Code secara *fitur & ekosistem*, seaman dan seringan Zed secara *arsitektur*.**

Setelah merge `5c70cc7` + `20c5152`, **lapisan keamanan paket, lifecycle dasar, offline cache, ekstensi data (tema/ikon/snippet), dev/local extension, health check/repair, dan auto-update dasar sudah naik kelas secara signifikan.**

Namun masih ada **beberapa bug/ketidakkonsistenan yang belum memenuhi syarat** (terutama **bypass Safe Mode untuk `nyawit.example-auth`**) serta **gap arsitektur besar** sebelum ekstensi benar-benar setara VS Code.

---

## 2. Rekap Perbaikan yang Sudah Beres di `5c70cc7` + `20c5152`

Daftar item kritis dari analisis sebelumnya (`711446b`) dan status terkininya:

| # | Item | Status | Bukti di Codebase |
|---|---|---|---|
| 1 | Verifikasi signature Ed25519 (pinned key resmi `nyawit-dev-2026`) sebelum download | ✅ **Selesai** | `crates/nyawit-extensions/src/store.rs` (`verify_official_signature`, `signed_payload`), `registry.rs` |
| 2 | Tar hardening (cek `entry_type`, tolak symlink/hardlink/device, tolak `..`/absolut/`./`, cap ukuran download/file/total/entri) | ✅ **Selesai** | `crates/nyawit-extensions/src/registry.rs` (`unpack_package`, `MAX_PACKAGE_*`) |
| 3 | Validasi `valid_extension_id` sebelum menyentuh disk | ✅ **Selesai** | `registry.rs` (`install_package_bytes_inner`) |
| 4 | Swap folder aman dengan staging unik `.{id}.tmp-<pid>-<n>` & backup rollback | ✅ **Selesai** | `registry.rs` (`staging_path`, `swap_staging_into_place`) |
| 5 | Cocokkan manifest di arsip (`id`, `version`, `kind`, `permissions`) vs `InstallPlan` + `check_payload_present` | ✅ **Selesai** | `registry.rs` (`check_manifest_matches`, `check_payload_present`) |
| 6 | Tolak unknown permissions & salah tipe `yanked` / `target-apps` / `permissions` di katalog | ✅ **Selesai** | `registry.rs` (`parse_registry_versions`, `parse_target_apps`) |
| 7 | Gerbang HTTPS pada semua `fetch()` & anti-redirect downgrade ke HTTP | ✅ **Selesai** | `registry.rs` (`normalise_url`, `.https_only(...)`) |
| 8 | Rollback record otomatis bila download gagal + guard `downloads_in_flight` | ✅ **Selesai** | `src/app/update/sidebar/extensions.rs` (`download_ready`, `ExtensionDownloadFailure`) |
| 9 | Uninstall menghapus folder payload di disk + tombstone default | ✅ **Selesai** | `src/app/update/sidebar/extensions.rs` (`ExtConfirm::Uninstall`) |
| 10 | `CatalogCache` persisten offline + revalidasi + tolak stempel masa depan | ✅ **Selesai** | `src/ui/sidebar/extensions.rs` (`ExtUiState::sanitized`, `Serialize`) |
| 11 | Fetch katalog *custom stores* (format registry & core JSON, resolve URL relatif, strip `verified`) | ✅ **Selesai** | `registry.rs` (`catalog_url_for_store`, `parse_store_catalog`) |
| 12 | `sanitized()` tidak lagi membuang record `nyawit.example-auth` saat restart | ✅ **Selesai** | `src/ui/sidebar/extensions.rs` (`if record.is_builtin() { continue; }`) |
| 13 | Ekstensi data hidup (tema, ikon SVG, snippet JS di script editor) + satu aktif per jenis | ✅ **Selesai** | `data.rs`, `snippets.rs`, `src/ui/theme.rs`, `src/ui/icons.rs`, `src/ui/request/scripts.rs` |
| 14 | Dev/local extension (inspect → consent → copy staging → manifest match → tolak symlink/`.git`/overlap) | ✅ **Selesai** | `crates/nyawit-extensions/src/local.rs` |
| 15 | Health check payload + tombol Repair/reinstall satu klik | ✅ **Selesai** | `crates/nyawit-extensions/src/health.rs`, `src/app/update/sidebar/extensions.rs` (`repair_asked`) |
| 16 | Auto-update berkala (6 jam) yang menghormati signature, izin baru, pin, & safe mode | ✅ **Selesai** (store resmi saja) | `installed.rs`, `src/app/update/sidebar/extensions.rs` (`auto_update_tick`) |

---

## 3. Perbaikan Lanjutan yang Baru Diselesaikan (Pasca-`2db42e3`)

| # | Lokasi | Perbaikan | Status |
|---|---|---|---|
| 1 | `src/ui/sidebar/extensions.rs` (`sync_example_auth_maps`), `src/app/request_ops.rs`, `src/app/update/sidebar/extensions.rs`, `src/app/session.rs` | **Tutup bypass Safe Mode & corrupt pada `nyawit.example-auth`.** `sync_example_auth_maps()` kini wajib menerima `safe_mode: bool` dan `healthy: bool`; semua caller (termasuk `send_request()`, boot, toggle, download, repair, local install) menghormati Safe Mode dan status payload corrupt. | ✅ **Selesai** |
| 2 | `crates/nyawit-extensions/src/host.rs` (`load_auth_extension_from_dir`), `src/app/request_ops.rs` | **Muat WASM `auth` dari disk** saat record terpasang ada (cached berdasarkan `(dir, manifest mtime, wasm mtime, granted)`, menolak symlink folder/manifest/entry, fail-closed jika rusak). Fallback ke embedded hanya bila belum ada record terpasang. | ✅ **Selesai** |
| 3 | `crates/nyawit-extensions/src/registry.rs` (`cleanup_orphaned_staging`), `src/app/update/sidebar/extensions.rs` (`cleanup_task`), `src/app/boot.rs` | **Pembersihan `.{id}.tmp-*` / `.bak` yatim saat boot** secara background (hanya menghapus entri yang lebih tua dari 10 menit, tidak mengikuti symlink). | ✅ **Selesai** |
| 4 | `src/app/boot.rs` (`cli_safe_mode`), `src/app/session.rs` (`restore_settings`) | **Flag CLI `--safe-mode`** untuk memulai aplikasi dengan ekstensi pihak ketiga dimatikan sementara (mempertahankan pilihan switch user). | ✅ **Selesai** |
| 5 | `crates/nyawit-extensions/src/registry.rs` (`fetch`) | **Reuse `ureq::Agent`** (di-cache per `(https_only, proxy)`). | ✅ **Selesai** |
| 6 | `src/app/update/sidebar/extensions.rs` (`defaults_ready`) | Rekam `checksum_sha256` & `installed_at_unix` dari katalog resmi saat default baru selesai diunduh, dan refresh health sebelum sync auth. | ✅ **Selesai** |
| 7 | `src/app/request_ops.rs` (`apply_example_auth`) | Fast-path deteksi *tainted variable* (`!value.contains(secret) && !value.contains('%') && !value.contains('+')`) sebelum memanggil `scrub_secret()`. | ✅ **Selesai** |

## 4. Yang MASIH Belum Memenuhi Syarat / Epic Arsitektur Tersisa

| Prioritas | Lokasi | Masalah / Celah | Dampak |
|---|---|---|---|
| 🟠 **Tinggi** | `src/app/update/sidebar/extensions.rs` (`defaults_ready`) | Default `nyawit.example-auth` masih otomatis di-register sebagai `enabled: true` + `granted_permissions: manifest.permissions` tanpa dialog opt-in pertama (sesuai keputusan UX default saat fresh install). | Keputusan produk: apakah default `auth` boleh auto-on atau wajib opt-in. |
| 🟡 **Menengah** | `src/app/update/sidebar/extensions.rs` (`confirm` vs `start_maintenance`) | `confirm()` masih *apply record dulu → download* (rollback bila gagal), sementara `repair`/`auto-update` *swap disk dulu → apply record*. | Masih ada jendela race record vs disk bila state berubah selama download. |
| 🟡 **Menengah** | `crates/nyawit-extensions/src/registry.rs` | Store kustom belum punya pinning kunci publik & belum ikut auto-update otomatis (masih checksum saja, tetap unverified). | Auto-update hanya untuk store resmi. |
| 🟡 **Menengah** | `src/app/update/sidebar/extensions.rs` | Belum ada pemicu Safe Mode otomatis (mis. crash berulang saat startup). | Baru tersedia toggle UI + flag CLI `--safe-mode`. |
| 🟢 **Rendah** | `src/ui/sidebar/extensions.rs` (~4.750 baris), `src/app/update/sidebar/extensions.rs` (~3.260 baris) | Dua file besar menampung state, persistensi, UI, Markdown, handler, dan tes. | Perlu dipecah menjadi sub-modul agar mudah dirawat. |

> *Catatan update terbaru:* Arsitektur inti ala Zed kini sudah diterapkan:
> - **WebAssembly Component Model (`wit/since_v0.2.0`)** dengan `wasmtime::component::bindgen!` di `crates/nyawit-extensions/src/component_host.rs`.
> - **Multi-version linker dispatcher (`VersionedAuthExtension`)** memilih `0.1.x` (core-WASM) vs `0.2.x` (Component Model) secara otomatis per manifest `api-version`.
> - **Guest SDK `crates/nyawit-extension-api`** (trait `Extension` dengan default impl + macro `register_extension!`, padanan `zed_extension_api`).
> - **Manifest multi-kapabilitas ala Zed** (`capabilities`, `themes`, `icon-themes`, `snippets` opsional) + validasi union izin, health check, dan loader `data.rs`/`snippets.rs`/`enabled_script_snippets()`/`active_candidates()`.
>
> *Sisa epic besar di Bagian 5:* Contribution Points (`commands`, `menus`, `keybindings`, `settings`), Declarative UI Engine di atas Iced, Host API (`storage`, `http` allowlist, `collections` scoped), `auth` di Runner/CLI, serta `nyawit-ext-cli` + hot reload lokal.

---

## 5. Matriks Kesenjangan: VS Code vs Nyawit API

| Area Kapabilitas | VS Code | Nyawit API Saat Ini | Yang Perlu Ditambahkan |
|---|---|---|---|
| **Model Runtime & ABI** | Node.js Extension Host | Core-WASM manual (`alloc` + JSON), **baru 1 versi kontrak `0.1.0`** | `wasmtime::component` + `wasmtime-wasi` terbatas, WIT berversi multi-versi linker (`since_v0.2.0`, dst.), loader dinamis `.wasm` dari disk (bukan embedded) |
| **Isolasi Fault / Crash** | Extension Host di proses terpisah | Sandbox Wasmtime in-process (fuel + memory cap) | Isolasi proses opsional / circuit breaker auto-disable sementara jika trap/timeout berulang |
| **Activation Events** | Lazy (`onCommand`, `onView`, `onLanguage`, dll.) | Flag `effective_enabled` / `sync_example_auth_maps` | `activation-events` di `extension.toml` + `ExtensionHost` manager untuk *lazy load* |
| **Contribution Points (Statis)** | `package.json`: commands, menus, views, keybindings, themes, icons, snippets, settings | Hanya `kind` + data file konvensi (`theme.json`, `icons.json`, `snippets.json`) | Skema deklaratif `[[commands]]`, `[[menus]]`, `[[keybindings]]`, `[[views]]`, `[[settings]]`, `[network]` di `extension.toml` |
| **Theme, Icons, Snippets** | Penuh | **Aktif** (tema token, icon SVG, snippet JS di script editor) | Perluas icon pack ke seluruh permukaan (bukan hanya folder/yang memanggil `extension_icon`), tambah snippet non-JS & template request ke menu New / Command Palette |
| **Commands, Menus & Keybindings** | Dinamis & bisa di-override | Hardcoded | Registry command/menu/keybinding dinamis dari manifest ekstensi + deteksi konflik |
| **Settings per Ekstensi** | JSON schema → form otomatis | Belum ada | Skema konfigurasi deklaratif (`string`, `bool`, `number`, `select`, `secret-ref`) + renderer form otomatis + persistensi per ekstensi |
| **Cakupan Surface Eksekusi** | Global di seluruh aplikasi | `theme`/`icons`/`snippets` global; **`auth` baru di tab GUI (`request_ops.rs`)** | Sambungkan `auth` (dan hook lain) ke **Collection Runner** dan **CLI (`nyawit-cli`)** |
| **Kategori Fungsional (Domain)** | Bahasa, formatter, linter, debugger, SCM, task | `theme`, `icons`, `snippets`, `auth` (embedded) | Implementasi host hook untuk: `dynamic-variable`, `transform`, `validator`, `importer`, `exporter`, `codegen`, `integration`, `protocol`, `component` |
| **UI Custom (Panel, Tab, Dialog, Status Bar)** | TreeView, StatusBarItem, QuickPick, InputBox, Webview | Belum ada | **Declarative UI Engine di atas Iced** (`UiNode` tree + event dispatch balik ke guest) untuk sidebar panel, request/response tab, toolbar, status bar, dialog/quick-pick/input-box |
| **Host API Kemampuan Eksternal** | `fs`, `http`, `env`, `child_process`, `clipboard`, `secretStorage`, `globalState` | Hanya `env.get_variable` (non-secret) | Host API berizin: `storage` (KV per ekstensi), `http` (allowlist domain/host, tanpa bocor secret), `collections.read/write` (scoped + audit log), `logger` (Output Channel), `notifications`, `events` |
| **Marketplace, Trust, Offline & Safe Mode** | Lengkap | Resmi Ed25519 + offline cache + custom fetch + repair + auto-update (resmi) + tombol Safe Mode | **Tutup bug bypass Safe Mode di `auth`**, tambah dukungan kunci publik opsional untuk custom store, auto-update custom store, `--safe-mode` CLI flag, pembersihan `.tmp`/`.bak` saat boot |
| **Developer Experience (DX)** | SDK TS, `vsce`, Extension Dev Host, hot reload | `local.rs` install folder lokal (tanpa reload otomatis) | Crate SDK (`nyawit-extension-api`), CLI resmi (`nyawit-ext-cli`: `new`, `build`, `validate`, `package`, `sign`), *file watcher* + hot reload dev extension |

---

## 5. Spesifikasi Teknis Utama yang Perlu Ditambahkan

1. **Perbaikan segera `sync_example_auth_maps()`:**
   - Tambahkan parameter `safe_mode: bool` (dan `corrupt: bool`) — atau langsung terima `&InstalledRegistry` dan gunakan `installed.effective_enabled(EXAMPLE_AUTH_ID)`.
   - Tambahkan unit test: *mengirim request saat Safe Mode ON (dan saat boot dalam Safe Mode) tidak boleh menandatangani request.*
2. **`ExtensionHost` manager (multi-ekstensi & dinamis):**
   - Muat `.wasm` dari `data_dir/extensions/<id>/<entry>` (bukan `example_auth_wasm()` hard-coded), cache modul terkompilasi per `(id, version, grant)`, jalankan tiap panggilan di `Store` baru.
   - Circuit breaker untuk trap/timeout berulang + Output Channel log per ekstensi.
3. **WASM Component Model (WIT multi-versi):**
   - Upgrade dari core-WASM `alloc`/`i64` JSON ke `wasmtime::component` (`wit/since_v0.2.0/`) dengan host interface: `variables`, `storage`, `http` (allowlist), `collections` (scoped), `ui`, `logger`.
4. **Perluasan `extension.toml` (Contribution Points):**
   - `activation-events`, `[[commands]]`, `[[menus.*]]`, `[[keybindings]]`, `[[views.*]]`, `[[settings]]`, `[network] allowed-hosts`.
5. **Declarative UI Engine di atas Iced:**
   - Enum `UiNode` (`Column`, `Row`, `Text`, `Heading`, `Badge`, `Button`, `TextInput`, `Checkbox`, `Select`, `Table`, `Tree`, `Tabs`, `Divider`, `Spacer`, `Scroll`, `Progress`, `CodeBlock`, `Empty`), batas kedalaman/node, fallback error card saat render gagal.
6. **SDK & CLI:**
   - `crates/nyawit-extension-api` (trait `Extension`, macro `register_extension!`, builder UI deklaratif).
   - `nyawit-ext-cli` (`new`, `build`, `validate`, `package`, `sign`).
7. **Pecah modul besar:**
   - Split `src/ui/sidebar/extensions.rs` (4.741 baris) dan `src/app/update/sidebar/extensions.rs` (3.134 baris) menjadi sub-modul (`state`, `persistence`, `list`, `detail`, `confirm`, `markdown`, `defaults`, `maintenance`, `auto_update`, `local`).

---

## 6. Batas yang Disengaja (Trade-off)

1. **Tidak memakai Webview/Chromium bebas** hanya demi HTML/CSS/JS seperti VS Code — menghindari lonjakan RAM, ukuran binary, dan celah keamanan.
2. **Pemisahan script vs ekstensi dipertahankan:** bahasa nyawit-engine sendiri (crate workspace `crates/nyawit-engine`, tanpa mesin JavaScript) untuk script per-request; **WASM** untuk ekstensi terpasang.
3. **Tidak membuka akses OS/proses bebas di sandbox default.** Integrasi CLI/SDK/LSP lokal di masa depan sebaiknya memakai mekanisme **sidecar stdio/JSON-RPC opt-in** dengan izin eksplisit.

---

## 7. Urutan Prioritas Berikutnya

1. **Hotfix segera (sesuai temuan #1–#3):**
   - Tutup bypass Safe Mode di `sync_example_auth_maps()` (dan cek `corrupt`).
   - Putuskan kebijakan default `nyawit.example-auth`: tetap auto-on atau wajib opt-in, serta simpan `checksum_sha256` pada record default.
   - Tambahkan pembersihan `.tmp-*` / `.bak` yatim saat boot + flag CLI `--safe-mode`.
   - Samakan `confirm()` ke pola *download dulu / verify / apply* atau catat status `PendingDownload` eksplisit di model agar tidak ada race state.
2. **Refactor & perluasan surface data/auth:**
   - Pecah `src/ui/sidebar/extensions.rs` & `src/app/update/sidebar/extensions.rs`.
   - Muat WASM `auth` dari disk (bukan embedded) lewat `ExtensionHost` dan sambungkan ke **Runner + CLI**.
   - Perluas icon pack & snippet ke seluruh UI + Command Palette.
3. **Naik ke Component Model (`since_v0.2.0`) + SDK/CLI:**
   - Implementasi hook `dynamic-variable`, `transform`, `validator`, `importer`, `exporter`, `codegen`.
   - Terbitkan `nyawit-extension-api` & `nyawit-ext-cli` + hot reload lokal.
4. **Contribution Points + Host API berizin:**
   - `commands`, `menus`, `keybindings`, `settings`, `storage` (KV), `http` (allowlist), `collections` (scoped + audit log), `logger`, `events`.
5. **Declarative UI Engine di atas Iced + komponen custom:**
   - Panel sidebar, request/response tab, status bar, dialog/quick-pick/input-box, lalu `ExtensionKind::Component`.
   - *Opsional:* sidecar stdio/JSON-RPC opt-in & isolasi proses WASM.
