# Review Tampilan UI — Nyawit API (`master` / `iced`)

Dokumen ini berisi hasil review visual menyeluruh terhadap aplikasi **Nyawit API v0.5.0** pada branch **`origin/master`** (commit `90750b7`, UI berbasis **`iced 0.14`** + **`iced-code-editor 0.3.13`**) yang di-build dan dijalankan langsung di Windows (`1600×1000` pada DPI 125% / `1280×800` logis), disertai **16 screenshot** di [`screenshots/`](screenshots/) dan analisis kode [`src/ui/`](../../src/ui/).

---

## Daftar Isi Folder `plan/master/`

| Dokumen / Folder | Deskripsi |
| :--- | :--- |
| [`README.md`](README.md) | Ringkasan eksekutif, matriks temuan pada UI `iced`, dan indeks screenshot |
| [`01-review-visual-detail.md`](01-review-visual-detail.md) | Review detail layar-demi-layar lengkap dengan seluruh 16 gambar tersemat |
| [`02-perbandingan-iced-vs-gpui.md`](02-perbandingan-iced-vs-gpui.md) | Perbandingan langsung **`master` (`iced`)** vs **`development` (`GPUI`)** + rekomendasi adopsi |
| [`screenshots/`](screenshots/) | 16 tangkapan layar langsung dari `nyawit.exe` versi `master` (`iced`) |

---

## Ringkasan Penilaian Umum (`master` / `iced`)

Versi `master` (`iced`) sudah memiliki UI yang sangat matang, padat fitur, dan rapi secara visual:
- **Titlebar kustom frameless** dengan dropdown workspace (`test api`), trigger **Command Palette** terpusat (`Search or run command` + `Ctrl K`), toggle collapse sidebar, toggle arah split (**Left/Right** ↔ **Top/Bottom**), dan kontrol jendela.
- **Icon rail vertikal 48 px** di sisi paling kiri (`Collections`, `History`, `Environments`, `Source control`, collapse, `Settings`), sehingga tidak pernah terjadi *tab wrapping* meski sidebar dipersempit.
- **9 tema bawaan lengkap dengan kartu pratinjau visual** di Settings (`Violet`, `Amber`, `Midnight`, `Nord`, `Dracula`, `Kanagawa`, `Solarized`, `Light`, dan `Hutan Malam`).
- **Start Card ("Get started")** yang bersih saat belum ada tab aktif, **dropdown menu** penuh untuk Method/Body/Environment, **Bulk edit** pada Params, dan **dukungan Git lengkap** di sidebar.

### Cuplikan Kondisi Utama (`master` / `iced`)

| Kondisi | Tangkapan Layar |
| :--- | :--- |
| **Layar Utama (Default Violet, Left/Right)** | ![Layar utama iced](screenshots/01-initial.png) |
| **Tema Hutan Malam (`iced`)** | ![Tema Hutan Malam di iced](screenshots/14-hutan-malam-theme.png) |
| **Tema Terang (`Light`)** | ![Tema terang di iced](screenshots/13-light-theme.png) |
| **Start Card (Empty State)** | ![Start card kosong di iced](screenshots/11-start-empty.png) |

---

## Matriks Temuan pada Versi `master` (`iced`)

| Prioritas | Kode | Temuan Visual / UX pada `iced` | Bukti | Lokasi Kode |
| :---: | :---: | :--- | :--- | :--- |
| **P1** | ICED-01 | **Translasi Bahasa Indonesia masih parsial**: meski tersedia opsi bahasa `Indonesia`, hampir seluruh layar utama masih memakai teks bahasa Inggris (*hardcoded*) seperti `Collections`, `Send`, `No response yet`, `Search or run command`, `Get started`. | [`01`](screenshots/01-initial.png), [`09`](screenshots/09-settings.png), [`11`](screenshots/11-start-empty.png) | [`src/main.rs`](../../src/main.rs#L3-L7), [`src/ui/settings/mod.rs`](../../src/ui/settings/mod.rs#L3-L5) |
| **P1** | ICED-02 | **Duplikasi entri `> Global` pada panel Environments** dan hint environment aktif yang belum jelas di beberapa kondisi workspace. | [`06`](screenshots/06-environments.png) | [`src/ui/sidebar/environments/mod.rs`](../../src/ui/sidebar/environments/mod.rs#L44-L49) |
| **P1** | ICED-03 | **Pesan error folder missing di Source Control terpotong di tepi kanan** (`C:\Users\...\ws-1a27ceca...`) karena path panjang di panel sidebar yang relatif sempit. | [`07`](screenshots/07-git.png) | [`src/ui/sidebar/git/mod.rs`](../../src/ui/sidebar/git/mod.rs) |
| **P2** | ICED-04 | **Baris `Timeout (ms)` berdiri sendiri di bawah URL bar**, memakan ruang vertikal ekstra meski pengguna jarang mengubah timeout per-request. | [`01`](screenshots/01-initial.png), [`02`](screenshots/02-params.png) | [`src/ui/request/url_bar.rs`](../../src/ui/request/url_bar.rs#L88-L104) |
| **P2** | ICED-05 | **Status bar bawah tampak kosong pada kondisi siap (tanpa repo Git / toast)**, menyisakan strip gelap tipis di bawah hairline tanpa info workspace atau shortcut ringkas. | [`01`](screenshots/01-initial.png), [`11`](screenshots/11-start-empty.png) | [`src/ui/layout/status_bar.rs`](../../src/ui/layout/status_bar.rs#L122-L163) |
| **P2** | ICED-06 | **Daftar History terlalu padat tanpa pemisah baris/badge chip** (`POST /api/hello?name=Nyawit 127.0.0.1:3000 200`): teks URL & host bertumpuk rapat dan ter-highlight tooltip saat hover. | [`05`](screenshots/05-history.png) | [`src/ui/sidebar/history/mod.rs`](../../src/ui/sidebar/history/mod.rs) |
| **P2** | ICED-07 | **Settings `Appearance` terpotong di bagian bawah (`Layout` card terpotong tepi bawah modal `880×600`)** jika tidak di-scroll. | [`12`](screenshots/12-settings-appearance.png) | [`src/ui/settings/appearance.rs`](../../src/ui/settings/appearance.rs#L33-L79) |
| **Note** | BUILD-01 | **Build Windows GNU (`x86_64-pc-windows-gnu`) gagal link `iced_aw` (`export ordinal too large: 188730`)** tanpa patch lokal `iced_aw` (`rlib`-only), sesuai catatan pada commit `f08e150`. | Log `cargo build` | [`Cargo.toml`](../../Cargo.toml#L204-L206) |

---

## Indeks Lengkap Screenshot (`plan/master/screenshots/`)

1. [`01-initial.png`](screenshots/01-initial.png) — Tampilan awal (tema `Violet`, tab `Auth`, split kiri-kanan)
2. [`02-params.png`](screenshots/02-params.png) — Sidebar `Satu` terbuka + tab `Params 1` (`name | Nyawit` + `Bulk edit`)
3. [`03-body.png`](screenshots/03-body.png) — Tab `Body` (`None`)
4. [`03-body-menu.png`](screenshots/03-body-menu.png) — Dropdown menu pemilih tipe Body (`None`, `JSON`, `Text`, `Form`, `GraphQL`)
5. [`03-body-json.png`](screenshots/03-body-json.png) — Editor Body mode `JSON` (`iced-code-editor` + tombol format `{}`)
6. [`04-scripts.png`](screenshots/04-scripts.png) — Tab `Scripts` (Pre-request Script & Test Script dalam 1 layar bertumpuk)
7. [`05-history.png`](screenshots/05-history.png) — Panel `History` (`Today` / `Yesterday`)
8. [`06-environments.png`](screenshots/06-environments.png) — Panel `Environments` & `Collection variables`
9. [`07-git.png`](screenshots/07-git.png) — Panel `Source control` (Git commit, remote, changes, history, repositories)
10. [`08-vertical-split.png`](screenshots/08-vertical-split.png) — Mode split atas-bawah (*Top/Bottom*) via tombol toggle di titlebar
11. [`09-settings.png`](screenshots/09-settings.png) — Dialog modal `Settings` (`General`)
12. [`10-command-palette.png`](screenshots/10-command-palette.png) — Overlay Command Palette (`Ctrl+K`) dengan bagian Requests, History, Commands
13. [`11-start-empty.png`](screenshots/11-start-empty.png) — Layar kosong (*Get started* card) saat semua tab ditutup
14. [`12-settings-appearance.png`](screenshots/12-settings-appearance.png) — Settings `Appearance` (9 kartu tema + kartu layout)
15. [`13-light-theme.png`](screenshots/13-light-theme.png) — Tema terang (`Light`)
16. [`14-hutan-malam-theme.png`](screenshots/14-hutan-malam-theme.png) — Tema `Hutan Malam` di `iced`
