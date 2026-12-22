# Plan Penuh Migrasi Bertahap UI: iced → GPUI (lib Nyawit sendiri)

Status: **F1 fondasi awal terimplementasi dan terverifikasi jalan** —
crate paralel `crates/nyawit-gpui` (shell sesuai §4 + adapter tema 9 tema di
`src/theme.rs`, `cargo check` + test tema hijau, binary jalan dengan shader
D3D11 asli dari `fxc.exe` Windows SDK, screenshot shell cocok dengan
baseline iced). Ikon memakai SVG Lucide tertanam (`assets/icons/`), bukan
glyph font PUA — shaping PUA tidak tergambar di GPUI/Windows.
Belum selesai di F1: `engine.rs` (runtime channel), `session.rs`, drag
splitter. Dokumen ini adalah sumber kebenaran tunggal migrasi. Selama fase ini kedua UI berjalan bersamaan dalam satu build/run:
`cargo build` membangun keduanya, `cargo run` membuka jendela iced dan
jendela GPUI sekaligus (satu binary, GPUI sebagai proses anak
`nyawit --gpui`; `--iced-only`/`NYAWIT_NO_GPUI=1` untuk iced saja,
build rilis hanya membuka GPUI dengan `NYAWIT_GPUI=1`). GPUI dibangun
sebagai crate paralel di repo yang sama, memakai `crates/*` yang
sama dan komponen dari
[`nyawit-editor-components`](https://github.com/nyawit-dev/nyawit-editor-components)
(rev `8ea2d9c` — sama persis dengan HEAD GitHub lib dan pin di `Cargo.toml` app).

## 1. Tujuan dan bukan tujuan

Tujuan:

- UI berpindah penuh dari iced ke GPUI **per bagian**, dengan tampilan
  yang sama (spesifikasi paritas di §4) di setiap bagian yang sudah pindah.
- Semua komponen generik baru lahir di lib sendiri
  (`nyawit-components` + `nyawit-editor-gpui`), bukan digambar ad-hoc di app.
- Kode backend dipertahankan: `crates/*` tidak ditulis ulang, hanya
  disesuaikan bila API-nya berubah karena pemakaian GPUI.
- Mengurangi kode turunan dengan cara yang sudah terukur: lapisan iced
  terhapus saat cutover, komponen baru adalah implementasi sendiri,
  dan tidak ada dependency turunan baru yang masuk.

Bukan tujuan:

- Rewrite `crates/*`, domain model, atau `nyawit-engine` (dependency
  eksternal di repo sendiri — cukup diisolasi).
- Pixel-identical dengan iced. Text shaping, scrollbar, dan IME GPUI
  berbeda secara inheren; targetnya *terlihat sama*, bukan byte sama.
- Mencampur widget iced dan GPUI dalam satu jendela (tidak mungkin:
  renderer dan event loop berbeda). Bertahapnya per aplikasi, bukan per widget.

## 2. Keadaan awal (terverifikasi dari repo)

| Fakta | Nilai |
|---|---|
| App sekarang | Root package `nyawit`, iced 0.14, Elm-style: `AppState` + `Message` + `update -> Task` + `view` |
| Ukuran UI iced | `src/ui/` 105 file / ±33k baris; `src/app/` 48 file / ±37k baris; `src/state` 9 file / ±6,5k baris |
| Backend | `crates/*` (core, formats, http, script, store, git, update, commands, cli) — tidak tergantung iced |
| Editor sekarang | `nyawit-editor` (lib sendiri, adapter iced) + `iced-code-editor` fork `rust-man-org` (khusus GraphQL LSP overlay) |
| Lib sendiri | `nyawit-editor-components` @ `8ea2d9c`: 67 komponen framework-agnostic + render GPUI + editor GPUI |
| GPUI lama | Commit `8195423`: app GPUI hand-rolled (`view.rs` 180KB), logika diduplikasi, tertinggal 71 commit dari HEAD. **Hanya referensi perilaku**, tidak dipakai sebagai basis kode |
| Fork base | `25eed9a` (Rustman v0.4.1). Sejak itu `src/` + `crates/`: +98.454 / −12.472 baris; ±67% baris saat ini baru menurut diff Git |

Keputusan dari fakta ini: **tidak** men-transplant app GPUI lama.
App GPUI baru ditulis per panel di atas lib sendiri, memakai
`crates/*` HEAD, dengan file iced sebagai spesifikasi perilaku
(screenshot + test + dokumen format), bukan sebagai teks yang disalin.

## 3. Arsitektur target

### Struktur repo selama migrasi

```
Cargo.toml                  (workspace, sama)
crates/
  nyawit-core/ ...          (tidak berubah)
  nyawit-gpui/              ← BARU: package app GPUI paralel
    Cargo.toml              [[bin]] name = "nyawit-gpui"
    src/
      main.rs               entry: runtime tokio + GPUI Application
      theme.rs              adapter Tokens app → warna komponen lib
      app.rs                state akar (Entity): tab, sidebar, chrome
      engine.rs             jembatan async: channel → cx.spawn → update entity
      session.rs            load/save AppSession (skema yang sama dgn iced)
      shell/                title/top bar, rail, status bar, layout root
      sidebar/              collections, history, environments, git
      request/              url_bar, params, headers, body, auth, scripts, ...
      response/             body, headers, cookies, tests, console
      settings/             halaman General..MCP
      dialogs/              palette, save, import/export, runner, ...
      realtime/             websocket, sse, grpc
src/                        ← iced, tidak disentuh selama migrasi
```

Module per panel meniru struktur `src/ui/` (bukan satu `view.rs` monolit),
supaya utang monolit branch lama tidak terulang.

### Runtime & async

- GPUI executor (`cx.spawn`) adalah satu-satunya jalur update UI.
- Tokio runtime dimiliki thread khusus app (pola sama seperti
  `StoreThread` sekarang), hasil pekerjaan masuk lewat `mpsc` lalu
  diteruskan ke `cx.spawn` di main thread. Store tetap di thread sendiri
  via `nyawit-store`.
- Pola supersede dipertahankan: setiap job (send, git, parse) membawa
  generation + `CancellationToken`; hasil basi dibuang — sama seperti
  `JobManager` iced sekarang, ditulis ulang versi GPUI-nya.

### Data & sesi — kompatibel dua arah sejak Bagian 0

- Workspace adalah folder YAML via `nyawit-store` — sama di kedua binary.
- Sesi memakai skema `AppSession` yang sama (`src/state/session.rs`
  sebagai spesifikasi). **Format `gpui-session.json` branch lama dibuang.**
- Hasilnya user bisa bolak-balik iced ↔ GPUI selama migrasi tanpa
  migrasi data, dan rollback per fase selalu mungkin.

### Tema

- `theme.rs` di crate GPUI adalah port data dari `src/ui/theme.rs`:
  tabel 9 tema + rumus turunan token (`accent_fill`, `accent_soft`,
  `readable()` kontras, dsb) diimplementasikan ulang dengan tipe warna
  sendiri (RGBA tuple), tanpa ketergantungan iced.
- Dari token itu diturunkan dua hal: warna komponen lib
  (`ComponentColors`/override `.styled()`) dan `nyawit_editor::Theme`
  untuk editor. Pola pemetaan mengikuti `app_theme()` di adapter iced
  `src/ui/widgets/nyawit_editor.rs` — sebagai spesifikasi, bukan salinan.
- Baris kontras WCAG yang diuji test iced (`contrast_tests` di `theme.rs`)
  dibawa sebagai test di crate GPUI.

## 4. Spesifikasi paritas UI (sumber: `src/ui/theme.rs`, `src/ui/layout/`)

### Anatomi layout (`ui/layout/mod.rs::view`)

```
[title bar kustom]                    ← hanya bila !system_title_bar
[rail 48px | sidebar          ][splitter][ main area                    ]
[tab strip 36px][URL bar (bila request)][pane request |/[pane response]]
[bottom Git tool window (opsional, di atas status bar)                  ]
[hairline][status bar 28px                                          ]
```

- Main area bergantian isi: start card, editor environment, file editor,
  git diff tab, example tab, atau request biasa (URL bar + panes).
- Pane request/response: side-by-side bila `horizontal_layout`, selain itu
  stacked; ukuran default & minimum dari tabel di bawah.
- Modal satu lapis di atas segalanya; popover (branch, version, variable)
  melayang di atas root.

### Ukuran (px logis)

| Token | Nilai | Token | Nilai |
|---|---|---|---|
| `RAIL_WIDTH` | 48 | `TAB_STRIP_HEIGHT` | 36 |
| `ROW_HEIGHT` | 28 | `TAB_BAR_HEIGHT` | 32 |
| `TABLE_ROW_HEIGHT` | 32 | `STATUS_BAR_HEIGHT` | 28 |
| `CONTROL_SM/MD/LG/XL` | 24/28/32/36 | `SIDE_BY_SIDE_MIN_WIDTH` | 1280 |
| `REQUEST_PANE` default | 520×320 | `MIN_REQUEST_PANE` | 320×240 |
| `MIN_RESPONSE_PANE` | 280×200 | `GUTTER_WIDTH` (editor) | 52 |
| `EDITOR_LINE_HEIGHT` | 20 | `DOT` / `HAIRLINE` | 6 / 1 |

Radius XS 4 / SM 6 / LG 10 (tidak ada pill). Spacing grid 4: 4, 8, 12, 16, 24.
Teks 11/12/13/15/18 dengan line-height absolut 18/20/24. Ikon Lucide 12/14/16.

### Tema & font

9 tema: Violet, Amber, Midnight, Nord, Dracula, Kanagawa, Solarized,
Light, Hutan Malam. Font yang sama persis: Noto Sans (+Medium),
JetBrains Mono, Lucide — dari `assets/fonts/`.

### Verifikasi visual

- Screenshot per panel dibandingkan `plan/master/screenshots/01–16`:
  awal, params, body (+menu, +JSON), scripts, history, environments, git,
  split vertikal, settings, palette, start card, appearance (9 tema),
  light, hutan malam.
- `visual_regression` di `src/app/boot/bench.rs` = harness existing
  (terikat font/OS/rasterizer yang sama).

## 5. Matriks gap komponen

Status: **Ada** = di lib, tinggal pakai. **Sesuaikan** = ada, perlu adapter
tema/ukuran/variant. **Buat** = belum ada.

Lib saat ini: katalog 67 komponen framework-agnostic di `nyawit-components`
(model saja, tanpa gpui/iced) + render GPUI di `nyawit-editor-gpui`, termasuk
binary `nyawit-showcase` untuk uji visual komponen.

### Komponen (`src/ui/components/` iced — 14 file, ±2,6k baris)

| Komponen | Lib | Status | Pekerjaan |
|---|---|---|---|
| `button` (328) | `Button`, `IconButton` | Sesuaikan | Mapping variant→`accent_fill`/`error_fill`; Size lib 22/28/34 → kontrol app 24/28/32/36 di adapter |
| `card` (28) | `Card`, `Callout` | Ada | — |
| `field` (112) | `TextField` | Sesuaikan + perluas | Lihat WP-L4 |
| `hover_box` (160) | `Popover`, `Tooltip` | Sesuaikan | Delay 450ms, pin di kartu, generation anti-stale (logika di app) |
| `icon_button` (79) | `IconButton` | Ada | Rail + tooltip shortcut di app |
| `kbd` (61) | — | **Buat (WP-L1)** | Chip kbd belum ada |
| `kv_table` (318) | `DataTable` generik | **Buat (WP-L3)** | Varian editable: lihat §6 |
| `menu` (638) | `Menu`, `MenuItem` | Sesuaikan | Satu menu terbuka (`MenuId` di app) |
| `progress` (308) | `ProgressBar`, `Spinner` | Ada + Sesuaikan | Loading bar tab strip 2px = variant app |
| `scroll` (111) | `Scrollbar` | Sesuaikan | Perilaku scroll container GPUI |
| `status_dot` (29) | `Badge` (terdekat) | **Buat (WP-L2)** | Dot 6px belum ada |
| `tab_bar` (224) | `Tab`, `TabBar` | Sesuaikan (WP-L6) | Underline 2px, dirty dot, tutup, edge fade, menu "+" |
| `tooltip` (67) | `Tooltip` | Ada | — |

### Widget (`src/ui/widgets/` iced — 14 file, ±3,8k baris di luar adapter editor)

| Widget | Target | Status | Pekerjaan |
|---|---|---|---|
| `nyawit_editor` (1260) | `nyawit-editor-gpui` | Sesuaikan (WP-L5) | Adapter+paint sudah ada; perlu token 9 tema app, variable overlay, fold klik, line tints diff |
| `panel_splitter` (308) | `Splitter` lib + adapter | Sesuaikan | Drag + min size per orientasi + persistensi |
| `sidebar_splitter` (170) | `Splitter` lib + adapter | Sesuaikan | Lebar sidebar 160–600px |
| `bottom_splitter` (173) | `Splitter` lib + adapter | Sesuaikan | Tinggi Git tool window |
| `resize_frame` (234) | Window GPUI | Keputusan | Default: titlebar native GPUI (diterima di paritas lama). Custom frame hanya bila revisi keputusan |
| `key_guard` (333) | App | Buat | Lapisan dispatch action GPUI (bukan widget) |
| `typing_scope` (195) | App | Buat | Scope keyboard area ketik |
| `focus_nav` (33) | App | Buat | Rantai fokus field |
| `keyed_list` (220) | `List` lib | Sesuaikan | Identitas row stabil |
| `kv_table` widget (83) | WP-L3 | Buat | Satu paket dengan kv_table |
| `overlay` (186) | `Modal`/`Popover` lib | Sesuaikan | Scrim + Esc di app |
| `toast_timer` (189) | `Notification` lib | Sesuaikan | Antrean + undo-delete 8s di app |
| `wheel_horizontal` (177) | App | Buat | Wheel horizontal tab strip |

Spesifik aplikasi (bukan komponen lib): pohon koleksi dengan drag-drop,
rename inline, context menu, spinner lazy-load — komposisi app di atas
`TreeNode`/`List` lib, dibuat pada Fase 1.

## 6. Work package di repo lib (`nyawit-editor-components`)

Setiap WP selesai bila: model framework-agnostic + render GPUI + contoh di
`nyawit-showcase` (screenshot) + test model. Setelah batch WP selesai,
rev pin di app di-bump, dan app tidak boleh memakai komponen setengah jadi.

| WP | Isi | Dipakai oleh |
|---|---|---|
| L1 | `Kbd` chip (label, ukuran dari tema) | Settings shortcuts, tooltip label |
| L2 | `StatusDot` (diameter, warna status, varian unsaved) | Tab strip, pohon koleksi |
| L3 | `KvTable` editable: model row (key/value/enabled/id stabil), placeholder-append saat mengetik, mode bulk (teks dua kolom), state fokus per sel; render GPUI: checkbox per row, input per sel, span warna per sel via callback tema | Fase 2 (Params/Headers) — **jalur kritis** |
| L4 | Perluasan field: API span berwarna (`{{variable}}`) untuk `TextField`, slot komponen di awal field (method picker URL bar), state error/disabled per tema | Fase 2 (URL bar, semua field) — **jalur kritis** |
| L5 | Editor: override span variabel menang atas syntax color dalam satu draw pass (port perilaku `merge_overrides` iced), hit-test hover variabel, gutter fold yang bisa diklik, line tints dokumen | Fase 2 (body, response, scripts) — **jalur kritis** |
| L6 | `TabBar` variant Nyawit: underline aktif 2px, dirty dot, tombol tutup, fade tepi saat overflow, slot menu "+" | Fase 1 (shell) |
| L7 | Perluasan tree: node loading/spinner, state rename inline, handle drag | Fase 1 (pohon koleksi) |

Yang **tidak** dibuat di lib (sengaja tetap di app): logika keyboard
app-level, posisi popover variabel, menu antrian toast, semua state
bisnis (tab, sesi, git). Lib tetap generik dan clean-room.

## 7. Fase migrasi di repo app

Enam fase berikutnya (F0 sudah: dokumen ini). Setiap fase berakhir hijau:
`cargo test --workspace` untuk crates yang disentuh, screenshot cocok
dengan baseline iced, dan binary iced tidak berubah perilakunya.

### F1 — Fondasi + shell (ukuran: L)

- `crates/nyawit-gpui` scaffold: bin `nyawit-gpui`, jendela 1280×800
  (`WINDOW_SIZE` iced), judul "Nyawit API", ikon `public/icon.png`,
  registrasi font `assets/fonts/` yang sama.
- `theme.rs`: port tabel 9 tema + rumus token turunan; test kontras
  di-port dari `theme.rs::contrast_tests`.
- `engine.rs`: runtime tokio thread + channel + pola generation/cancel.
- `session.rs`: load/save `AppSession` skema yang sama.
- Shell: layout akar sesuai §4 (top bar aplikasi + titlebar native GPUI
  sebagai keputusan default, rail 48px dengan `IconButton`+`Tooltip` lib,
  sidebar kosong ber-splitter, tab strip kosong, status bar), zoom via
  skala font aplikasi (bukan resize layout — pengecualian paritas lama,
  diterima) dan layout kanan/bawah/otomatis dari `horizontal_layout`.
- Start card saat tidak ada tab aktif.
- Gate: screenshot shell vs `screenshots/01, 08, 11, 13, 14`.

### F2 — Shell lengkap + Collections (ukuran: L)

- Sidebar panel: pohon koleksi/grup/request dari `nyawit-store`
  (lazy-load folder per `app/lazy.rs` sebagai spesifikasi perilaku:
  metadata dulu, isi folder saat dibuka, spinner di baris folder).
- Interaksi pohon: pilih, expand/collapse, klik-kanan menu (lib `Menu`),
  rename inline, drag-drop antar grup/koleksi (WP-L7), undo-delete toast,
  pencarian teks di `index.json` store.
- Workspace switcher di header sidebar + dialog workspace dasar.
- Panel History dan Environments dasar (list + pilih aktif) — pindah penuh
  ke F4 bila bentrok jadwal.
- Gate: screenshot `02, 05, 06` + skenario drag/rename/undo manual.

### F3 — Inti API (ukuran: XL) — jalur kritis

- Tab manager sendiri: buka/tutup/switch tab, dirty dot, simpan-tab saat
  tutup, session restore tab (termasuk editor deferred seperti iced:
  hanya tab aktif yang editornya dibangun saat boot).
- URL bar (WP-L4 dipakai penuh): method menu, env picker ter-scope
  koleksi, preview URL ter-expand di bawah field, tombol Send warna
  `accent_fill`, shortcut Ctrl+Enter/L.
- Request pane: Params & Headers dengan `KvTable` baru (WP-L3) termasuk
  baris placeholder, bulk edit, saran Content-Type; Body (JSON/teks/
  form-data+file picker, GraphQL query+variabel tanpa LSP dulu);
  Auth semua tipe yang ada di `domain` (Bearer/Basic/API key/Cookie/JWT/
  OAuth2 + enterprise fields sebagai field teks biasa).
- Response pane: viewer editor read-only (WP-L5), paging & pencarian
  seluruh body (perilaku `services/format.rs`), headers, cookies,
  tests + console terpisah, kartu state kosong/loading/gagal + Retry,
  preview biner (gambar dirender, lainya hex/size).
- Jalur kirim: resolve env sesuai scope (global < collection < folder env
  < aktif) → pre-request scripts (global lalu per-request) → expand
  variabel → `nyawit-core::Runner` + `nyawit-http` → test scripts →
  history. Timeout dari setting global / per-request.
- Gate: screenshot `02, 03*, 04, 05`, kirim nyata ke server lokal
  (fixture `Sampel/Servertest`), undo/redo body, variabel tak ter-resolve.

### F4 — Pelengkap request + panel aplikasi (ukuran: XL)

- Request: tab Scripts (editor pre/test), Assert table, Docs
  (MarkdownPreview lib, mode edit), Settings tab (timeout, tags),
  save dialog (pilih koleksi/grup, Ctrl+Shift+S), upstream-changed banner,
  import cURL (clipboard/dialog) & Copy as cURL, generate-code dialog.
- Sidebar penuh: History (filter hari, buka sebagai draft), Environments
  editor variabel lengkap (masking secret pada draft), collection variables.
- Settings 6 halaman: General (timeout, global scripts **multi-baris**
  di editor — menutup gap lama GPUI, toggle titlebar), Appearance
  (kartu 9 tema, layout, zoom, wrap response), Network & TLS (pin TLS,
  HTTP/1.1 only, abaikan sertifikat, PAC), Git identity, Shortcuts
  (daftar + rebind bila sempat; minimal daftar akurat), About + Updates
  (cek/pasang via `nyawit-update`), AI/MCP (daftar koleksi + izin —
  servernya menyusul F6).
- Git: panel Source Control (grup perubahan + checkbox stage, commit,
  commit+push), branch popup, bottom Git Log (grafik branch), diff tab
  dua editor dengan simpan eksplisit, dialog konflik & push.
- Runner dialog (run koleksi, data file CSV/JSON, laporan JSON/HTML/JUnit
  via pola CLI yang sama).
- Gate: screenshot `04, 06, 07, 09, 12`; skenario commit/push lokal,
  runner ke server lokal.

### F5 — Chrome & realtime (ukuran: L)

- Command palette berkategori (Requests, History, Commands) dengan
  navigasi keyboard penuh dan badge shortcut.
- Dialog yang tersisa: workspace lengkap, `.bru` migration, export &
  import clash, refresh-dari-URL, collab/conflict workspace, lokasi
  koleksi, info/settings koleksi, share, quit/close-confirm.
- Variable hover popover penuh: lihat nilai, edit in-place, salin,
  sumber variabel (layer pemenang resolusi).
- Toast + panel notifikasi/versi kanan-bawah; status bar penuh
  (branch, TLS-off chip, error store, workspace tidak terbuka).
- WebSocket (feed per tab, kirim draft, frame biner hex), SSE (feed
  event), gRPC (reflection, pilih service/method, call unary; streaming
  tetap ditandai belum bisa — batas mesin `nyawit-http`).
- Gate: screenshot `10` (palette); skenario WS/SSE/gRPC ke server lokal.

### F6 — Ekor & jembatan MCP (ukuran: M, kecuali MCP)

- Spreadsheet preview response (dependency `calamine` pindah ke crate GPUI).
- Example tab penuh: buat dari response, edit mode (request+response),
  Try, rename/clone/delete/generate-code.
- File editor app/JS di pohon koleksi + preview di browser sistem.
- Mock server: **non-tujuan** — itu fitur branch GPUI lama tanpa mesin di
  `crates` HEAD. Hanya masuk bila diputuskan jadi fitur produk, dengan
  mesin baru di `crates/nyawit-http` atau crate sendiri.
- MCP bridge: protokol `nyawit-commands` sudah UI-agnostic (registry +
  `gui_server`); yang harus dibuat = handler `ui.inspect`/
  `ui.screenshot` ke jendela GPUI. Screenshot GPUI ke piksel perlu
  spike terpisah di awal F6; bila tidak tersedia, `ui.inspect` saja dan
  screenshot dinyatakan tidak didukung sementara (tertulis di docs).
- Alur update: cek + pasang + restart. Restart otomatis (spawn ulang
  binary) dicoba; bila platform menolak, tombol Restart yang menutup
  app setelah instalasi (pengecualian paritas yang sama seperti GPUI lama).
- Gate: screenshot contoh spreadsheet & example tab; `nyawit-cli mcp`
  terhubung ke jendela GPUI.

### F7 — Cutover (ukuran: S–M)

1. **Matriks paritas final** diperbarui (format `docs/UI-PARITY.md` lama):
   setiap permukaan ✅ atau pengecualian tertulis + alasan.
2. Binary GPUI mengganti nama menjadi `nyawit` (crate `nyawit-gpui`
   menjadi package app utama; root package iced dihapus beserta
   `src/main.rs`, `src/ui/`, glue iced di `src/app|state|message.rs`,
   dependency iced + patch `iced-code-editor` di `Cargo.toml`).
3. Packaging & CI: workflow release menunjuk binary GPUI; build
   `--no-default-features` tetap bisa (updater keluar).
4. Branding/lisensi: teks "Fork of Rustman" dihapus dari permukaan
   publik (readme, About, metadata) diganti baris kredit sopan;
   **`LICENSE` tetap** — copyright MIT upstream wajib selama kode
   turunan backend masih didistribusikan. Ganti dengan kredit, jangan hapus.
5. Data user: tidak ada migrasi — workspace YAML dan `AppSession` yang
   sama sudah dipakai kedua binary sejak F1.

## 8. Verifikasi di setiap fase

| Aspek | Cara |
|---|---|
| Backend tidak regresi | `cargo test --workspace --all-targets` (dan `--no-default-features` di gerbang rilis) |
| Format file tidak berubah | Golden tests existing (`src/golden_tests.rs`, fixtures) tetap hijau — GPUI menulis format yang sama |
| Tampilan tidak berubah | Screenshot per panel vs `plan/master/screenshots/`; checklist §4 per fase |
| Komponen lib benar | Showcase lib (`cargo run -p nyawit-showcase` di repo lib) untuk WP baru, sebelum dipakai app |
| Kinerja editor/response besar | Skenario sama dengan iced: body 10MB terpaging, pencarian seluruh body, tanpa freeze |

## 9. Risiko dan mitigasi

| Risiko | Mitigasi |
|---|---|
| GPUI 0.3 masih bergerak (API berubah antar versi) | Pin versi persis sama dengan lib (`gpui 0.3`); bump hanya lewat satu PR khusus + uji showcase |
| Logika app iced dan GPUI diverged selama migrasi | iced dibekukan untuk fitur (bugfix saja); perubahan `crates/*` wajib hijau di kedua binary (CI) |
| Monolit `view.rs` terulang | Struktur module per panel (§3); review menolak file view raksasa baru |
| Text shaping/IME GPUI berbeda | Diterima sebagai pengecualian global (§1); verifikasi manual field kritis (URL, editor) di F3 |
| Titlebar native vs kustom | Keputusan default F1: native + top bar aplikasi; `system_title_bar` iced dipetakan ke perilaku itu, didokumentasikan sebagai pengecualian |
| GraphQL LSP overlay hilang | F3 tanpa LSP (query+variabel jalan); completion milikmu di `nyawit-editor` dievaluasi terpisah setelah F3 |
| Screenshot MCP tidak bisa | Spike di awal F6 (§F6); degradasi tertulis, bukan gagal diam-diam |
| Build Windows/GNU & Linux | GPUI sejak awal terbukti build bersih di Windows MinGW tanpa patch `iced_aw` (temuan perbandingan lama); CI kedua binary di Linux/Windows/macOS seperti sekarang |

## 10. Urutan kerja ringkas

```
F1 fondasi+shell ──► F2 collections ──► F3 inti API ──► F4 pelengkap+panel
                                  └─ WP-L3/L4/L5 (lib) sebelum F3
F4 ──► F5 chrome+realtime ──► F6 ekor+MCP ──► F7 cutover
```

Ukuran total kasar (solo): F1 L, F2 L, F3 XL, F4 XL, F5 L, F6 M, F7 S–M —
dengan WP lib L1–L7 berjalan mendahului fase pemakainya. Angka ini
urutan relatif untuk perencanaan, bukan janji tanggal: gerbang antar-fase
adalah screenshot + test hijau, bukan kalender.

Keputusan yang masih terbuka dan ditunda ke fasenya:

1. Titlebar native vs kustom — default native, diputuskan final di F1.
2. GraphQL LSP — tanpa LSP di F3; evaluasi di lib setelahnya.
3. `ui.screenshot` MCP — spike F6.
4. Zoom: skala tipografi saja (paritas lama) vs skala jendela penuh —
   keputusan F1, default mengikuti paritas lama.

## 11. Peta komponen saat ini (2026-12-22)

Arah yang berlaku: iced digantikan sepenuhnya nanti oleh UI yang
dibangun sendiri di GPUI, tampilan dipertahankan sama. UI yang belum
ada dibangun dari GPUI, bukan iced lagi. Selama fase ini keduanya
berjalan bersamaan dalam satu build/run (`cargo run` membuka keduanya).

| Permukaan | Sudah GPUI | Masih iced | Belum ada di GPUI |
|---|---|---|---|
| Shell: top bar, rail, sidebar kerangka, tab strip kerangka, status bar | ✅ | — | splitter, tooltip rail |
| Start card | ✅ | — | — |
| Panel versi & notifikasi kanan bawah (bell, badge, wrap, Clear) | ✅ | ✅ (yang berlaku) | mesin notifikasi/update (engine) |
| Tema 9 + token | ✅ port data | sumber | sumber bersama anti-drift |
| Sidebar isi: collections/history/environments/git | — | ✅ | pohon, menu, drag, rename |
| Request: URL bar, params, headers, body, auth, scripts | — | ✅ | semua (WP-L3/L4/L5 lib dulu) |
| Response: viewer, headers, cookies, tests, console | — | ✅ | semua |
| Settings, dialog, palette, Git panel/Log/diff, runner | — | ✅ | semua |
| Realtime WS/SSE/gRPC, example tab, MCP UI handler | — | ✅ | semua |
| Library komponen `nyawit-editor-components` dipakai GPUI | — | editor iced | integrasi lib (WP-L1..L7) |

Urutan bertahap berikutnya mengikuti §7: F1 lanjutan (engine, session,
splitter) → F2 collections → F3 inti API → F4 pelengkap → F5 chrome &
realtime → F6 MCP → F7 cutover.
