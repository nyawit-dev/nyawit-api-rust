# Perbandingan Langsung: `master` (`iced`) vs `development` (`GPUI`)

Perbandingan ini disusun berdasarkan hasil build, eksekusi langsung, dan tangkapan layar pada kedua branch di mesin yang sama (`Windows 125% DPI`):
- **`master` (`90750b7`)**: UI **`iced 0.14`** + `iced-code-editor 0.3.13` ([`plan/master/screenshots/`](screenshots/))
- **`development` (`065fa8e`)**: UI **`gpui 0.3`** + `nyawit-editor-components` ([`plan/screenshots/`](https://github.com/nyawit-dev/nyawit-api-rust/tree/development/plan/screenshots) di branch `development`)

---

## Perbandingan Visual Berdampingan

| Aspek | `master` (`iced`) | `development` (`GPUI` — file di branch `development`) |
| :--- | :---: | :--- |
| **Empty State (Tanpa Tab)** | ![iced start](screenshots/11-start-empty.png) | [`plan/screenshots/02-koleksi-panel.png`](https://github.com/nyawit-dev/nyawit-api-rust/blob/development/plan/screenshots/02-koleksi-panel.png?raw=true) |
| **Request Aktif (`Hutan Malam`)** | ![iced hutan malam](screenshots/14-hutan-malam-theme.png) | [`plan/screenshots/03-active-request.png`](https://github.com/nyawit-dev/nyawit-api-rust/blob/development/plan/screenshots/03-active-request.png?raw=true) |
| **Tema Terang** | ![iced light](screenshots/13-light-theme.png) | [`plan/screenshots/10-light-theme.png`](https://github.com/nyawit-dev/nyawit-api-rust/blob/development/plan/screenshots/10-light-theme.png?raw=true) |
| **Command Palette (`Ctrl+K`)** | ![iced palette](screenshots/10-command-palette.png) | [`plan/screenshots/11-command-palette.png`](https://github.com/nyawit-dev/nyawit-api-rust/blob/development/plan/screenshots/11-command-palette.png?raw=true) |

---

## Tabel Perbandingan Fitur & Kualitas UI

| Kategori | `master` (`iced 0.14`) | `development` (`GPUI 0.3`) | Keunggulan Saat Ini |
| :--- | :--- | :--- | :---: |
| **Build di Windows GNU** | Membutuhkan patch lokal `iced_aw` (`export ordinal too large` pada `ld.exe`) | Build murni langsung sukses dengan MinGW/w64devkit tanpa patch eksternal | **GPUI** |
| **Titlebar & Chrome** | Custom frameless titlebar (workspace switcher, search bar, layout toggle, window controls) | Titlebar sistem Windows standar + top bar aplikasi terpisah | **`iced`** |
| **Navigasi Sidebar** | Icon rail vertikal 48 px (`Collections`, `History`, `Environments`, `Git`, `Settings`) — selalu muat & rapi | 5 tombol teks horizontal dengan `flex_wrap` — tombol `Atur` jatuh ke baris ke-2 (`UI-01`) | **`iced`** |
| **Empty State (0 Tab)** | Kartu **"Get started"** dengan 4 aksi cepat & shortcut | Teks `"Tidak ada tab aktif."`, namun tab `Params..Tests` & pesan `"Isi URL lalu Kirim"` tetap tampil (`UI-02`) | **`iced`** |
| **Split & Resize Panel** | Mendukung **Left/Right** ↔ **Top/Bottom**, *drag splitter* vertikal/horizontal, dan collapse sidebar | Split atas-bawah statis 50/50 dan sidebar terkunci `300px` (`UI-07`) | **`iced`** |
| **Konsistensi Warna CTA (`Kirim`)** | Tombol `Send` mengikuti warna aksen tema aktif (hijau pada `Hutan Malam`, ungu pada `Violet`) | Tombol `Kirim` berwarna biru cerah meski seluruh tema berwarna hijau Hutan (`UI-05`) | **`iced`** |
| **Pemilih Method/Body/Auth/Env** | Popover dropdown list sejati (1 klik langsung pilih) | Cycle-on-click (harus klik berulang untuk berpindah opsi) (`UI-12`) | **`iced`** |
| **Input Teks & Editor** | `text_input` & `iced-code-editor` penuh (clipboard, seleksi, cursor klik, `{}` Format JSON, placeholder tetap ada) | Custom `field()` & `render_editor`: placeholder hilang saat fokus, tanpa `Ctrl+C/V/X` di field, tanpa seleksi blok (`UI-04`, `UI-14`) | **`iced`** |
| **Command Palette (`Ctrl+K`)** | Terkategori (`Requests`, `History`, `Commands`), navigasi keyboard + `↵`, timestamp relatif, badge shortcut | Daftar flat tanpa navigasi panah/Enter, tanpa kategori, snackbar menembus backdrop (`UI-03`, `UI-09`) | **`iced`** |
| **Bahasa / Lokalisasi** | Sebagian besar masih bahasa Inggris meski ada toggle `Indonesia` (`ICED-01`) | Konsisten berbahasa Indonesia di seluruh antarmuka (hanya shortcut top bar `⌘K` perlu disesuaikan ke `Ctrl+K` di Windows) | **GPUI** |
| **Tema Bawaan** | 9 tema (`Violet`, `Amber`, `Midnight`, `Nord`, `Dracula`, `Kanagawa`, `Solarized`, `Light`, `Hutan Malam`) | 2 tema (`Hutan Malam`, `Hutan Siang`) dengan identitas hijau Nyawit yang kuat | **`iced`** |
| **Panel Runner & Git** | Git lengkap di sidebar; Runner sebagai dialog; sudah ada WS/SSE/gRPC | Runner terintegrasi di sidebar (`Runner`), Git baru sebatas status + `Init Git`, Settings ringkas | **`iced`** (kelengkapan), **GPUI** (kesederhanaan) |

---

## Kesimpulan & Rekomendasi

1. **Dari sisi fondasi teknis & tooling build (`Windows GNU` + ukuran kode UI)**:
   - Branch `development` (**GPUI**) jauh lebih ringan (`~4.3k` baris kode UI di `src/*.rs`) dan langsung terkompilasi bersih di Windows MinGW tanpa masalah linker `iced_aw`.
2. **Dari sisi kelengkapan UI/UX saat ini**:
   - Branch `master` (**`iced`**) unggul jauh pada pengalaman pengguna harian: *icon rail* yang rapi, *Start Card*, *dropdown menu*, *split layout* yang bisa diubah orientasi & ukurannya, *clipboard/selection* penuh pada input & editor, warna tombol `Send` yang konsisten dengan tema `Hutan Malam`, serta *Command Palette* yang terstruktur.
3. **Langkah Paling Efektif ke Depan**:
   - Pertahankan **GPUI (`development`)** sebagai basis jangka panjang jika ingin arsitektur UI yang lebih ringkas dan ramah build, **lalu prioritaskan perbaikan Fase P0–P2 pada [`plan/02-roadmap-perbaikan-ui.md`](https://github.com/nyawit-dev/nyawit-api-rust/blob/development/plan/02-roadmap-perbaikan-ui.md)** dengan mengadopsi pola UX terbaik dari `master` (`iced`), terutama:
     1. Perbaiki tab sidebar agar 1 baris (`UI-01`) atau pakai *icon rail* / segmen kompak.
     2. Adopsi *Start Card* yang bersih saat tidak ada tab aktif (`UI-02`).
     3. Selaraskan tombol `Kirim` dengan aksen hijau `Hutan` seperti di `iced` `Hutan Malam` (`UI-05`).
     4. Tambahkan clipboard (`Ctrl+C/V/X/A`), placeholder saat fokus, serta z-order & auto-dismiss snackbar (`UI-03`, `UI-04`).
     5. Tambahkan *drag splitter* + opsi split kiri-kanan/atas-bawah dan *dropdown* pemilih (`UI-07`, `UI-12`).
