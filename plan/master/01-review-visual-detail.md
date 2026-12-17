# Review Visual Detail Per Layar — Nyawit API (`master` / `iced`)

Dokumen ini mengulas ke-16 tangkapan layar aplikasi `nyawit.exe` versi **`origin/master` (`iced`)** beserta temuan UI/UX pada tiap layar.

---

## 1. Layar Utama & URL Bar

![Tampilan awal iced](screenshots/01-initial.png)

- **Kelebihan**: Titlebar kustom terintegrasi rapi (logo + workspace selector `test api`, search palette `Ctrl K` di tengah, toggle layout & kontrol jendela di kanan). Icon rail 48 px menjaga navigasi tetap di 1 kolom ramping tanpa memakan ruang teks.
- **Temuan**: Input `Timeout (ms)` berada di baris tambahan di bawah URL bar (`ICED-04`), dan status bar di paling bawah terlihat kosong saat belum ada repo Git aktif maupun toast pesan (`ICED-05`).

---

## 2. Koleksi & Tab Params

![Tab Params dan pohon koleksi](screenshots/02-params.png)

- **Kelebihan**: Tabel key-value bergaya spreadsheet sangat bersih (`[✓] name | Nyawit` + baris placeholder `Add parameter | Value`) dan tombol `Bulk edit` tersedia di kanan atas.
- **Temuan**: Ketika baris request di pohon koleksi tidak di-hover, tombol `⋯` tersembunyi (bersih), dan indikator jumlah param (`Params 1`) sangat membantu.

---

## 3. Tab Body, Dropdown Menu, & Editor JSON

| Body Kosong | Dropdown Tipe Body | Editor JSON (`{}`) |
| :---: | :---: | :---: |
| ![Body None](screenshots/03-body.png) | ![Dropdown Body type](screenshots/03-body-menu.png) | ![Body JSON editor](screenshots/03-body-json.png) |

- **Kelebihan**: Dropdown `None v` membuka menu mengambang dengan posisi rapi (tidak perlu klik berkali-kali untuk memutar tipe body). Saat mode `JSON` dipilih, muncul ikon `{}` (*Format JSON*) tepat di sebelah kiri pemilih tipe.

---

## 4. Tab Scripts (Pre-request & Test Script Sekaligus)

![Tab Scripts](screenshots/04-scripts.png)

- **Kelebihan**: `Pre-request Script` dan `Test Script` tampil sekaligus dalam split vertikal dengan catatan bantuan ringkas (`Runs before each request · env(), set_header()` dan `Runs after response · use test(name, condition)`), sehingga pengguna tidak perlu bolak-balik tab saat menulis skrip.

---

## 5. Sidebar History

![Panel History](screenshots/05-history.png)

- **Kelebihan**: Pengelompokan waktu (`Today`, `Yesterday`) memudahkan pelacakan kronologis.
- **Temuan (`ICED-06`)**: Daftar riwayat sangat rapat tanpa pemisah kartu atau chip latar status, dan panjang URL + host (`127.0.0.1:3000`) berdekatan sehingga agak padat dipindai cepat.

---

## 6. Sidebar Environments

![Panel Environments](screenshots/06-environments.png)

- **Kelebihan**: Memiliki bagian terpisah di bawah untuk `Collection variables` (`Satu >`) sebagai cakupan menengah antara Global dan Environment aktif.
- **Temuan (`ICED-02`)**: Terlihat dua entri `> Global` yang identik pada daftar environment.

---

## 7. Sidebar Source Control (Git)

![Panel Source control](screenshots/07-git.png)

- **Kelebihan**: Menyediakan antarmuka Git lengkap langsung di dalam aplikasi (Commit message, tombol Commit, Remote URL, Changes, History commits, daftar Repositories, Clone from URL, Open folder).
- **Temuan (`ICED-03`)**: Pesan error berwarna kuning di bagian atas (`C:\Users\ringga\...\satu-oc836b26...`) terpotong di tepi kanan kontainer sidebar.

---

## 8. Toggle Split Atas-Bawah (*Top/Bottom*)

![Vertical Split Layout](screenshots/08-vertical-split.png)

- **Kelebihan**: Pengguna bisa mengganti orientasi Request/Response secara instan dari tombol di titlebar (`Left/Right` ↔ `Top/Bottom`), lengkap dengan *drag splitter* untuk mengatur proporsi panel.

---

## 9. Dialog Settings & Halaman Appearance

| Settings General | Settings Appearance |
| :---: | :---: |
| ![Settings General](screenshots/09-settings.png) | ![Settings Appearance](screenshots/12-settings-appearance.png) |

- **Kelebihan**: Modal `Settings` (`880×600`) tertata sangat profesional dengan 6 kategori (`General`, `Appearance`, `Network & TLS`, `Git`, `Shortcuts`, `About`). Halaman `Appearance` menampilkan **9 kartu tema** dengan pratinjau miniature UI (`Violet`, `Amber`, `Midnight`, `Nord`, `Dracula`, `Kanagawa`, `Solarized`, `Light`, `Hutan Malam`).
- **Temuan (`ICED-01`, `ICED-07`)**: Opsi bahasa `Indonesia` baru menerjemahkan sebagian kecil teks; dan di halaman `Appearance`, kartu `Layout` (`Left / Right`, `Top / Bottom`) terpotong di tepi bawah modal sebelum di-scroll.

---

## 10. Command Palette (`Ctrl+K`)

![Command Palette iced](screenshots/10-command-palette.png)

- **Kelebihan**: Sangat terstruktur! Memisahkan hasil menjadi kategori **`Requests`**, **`History`** (lengkap dengan status `Error` dan waktu relatif `56 min ago`), dan **`Commands`** (lengkap dengan badge shortcut `Ctrl T`, `Ctrl I`, ikon `↵` pada item aktif, serta keycap `Esc` di dalam kotak pencarian).

---

## 11. Layar Kosong (*Get Started* Card)

![Start Card Empty State](screenshots/11-start-empty.png)

- **Kelebihan**: Ketika seluruh tab ditutup, antarmuka tidak menyisakan panel kosong yang membingungkan, melainkan menampilkan kartu **"Get started"** dengan 4 aksi cepat (`New request Ctrl L`, `Import cURL Ctrl I`, `Import collection`, `Try a sample request`) serta catatan privasi `"Everything stays on this machine. No account, no telemetry."`.

---

## 12. Tema `Light` & `Hutan Malam` di `iced`

| Tema `Light` (`iced`) | Tema `Hutan Malam` (`iced`) |
| :---: | :---: |
| ![Light theme iced](screenshots/13-light-theme.png) | ![Hutan Malam iced](screenshots/14-hutan-malam-theme.png) |

- **Kelebihan**: Pada tema `Hutan Malam` (`14-hutan-malam-theme.png`), tombol `Send` menggunakan aksen hijau terang yang sepenuhnya selaras dengan palet hutan hijau gelap, dan mode `Light` (`13-light-theme.png`) memiliki kontras bersih dengan permukaan abu-ungu lembut yang konsisten.
