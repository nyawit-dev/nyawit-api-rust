# Perencanaan Sistem Ekstensi WASM Nyawit API

Status: perencanaan, branch `feature-experimental`. Belum ada kode ekstensi
yang diterbitkan. Dokumen ini adalah peta pengembangan dari yang paling
ringan sampai paling berat, meniru model ekstensi Zed yang terbukti:
ekstensi ditulis (utamanya) dalam Rust, dikompilasi ke WebAssembly,
dijalankan di sandbox di dalam aplikasi, dan berkomunikasi dengan aplikasi
lewat kontrak antarmuka berversi.

Keputusan dasar yang sudah diambil Tuan:

- Ekstensi resmi memakai **WASM**, bukan Lua. Lua/script yang sudah ada
  tetap untuk script request (`bru.*`), bukan untuk ekstensi.
- Cakupan akhirnya **semua yang dibutuhkan**: tema, ikon, feature lengkap
  sampai UI, dan komponen yang bisa di-custom user.
- Pengembangan di branch `feature-experimental`; `master` dan
  `development` tidak disentuh sampai Tuan memerintahkan merge.

## 1. Arsitektur

### 1.1 Engine: Wasmtime, bukan engine buatan sendiri

Kita **tidak** membuat engine WASM sendiri. Host memakai
[Wasmtime](https://wasmtime.dev/) — engine yang sama dengan Zed — lewat
crate `wasmtime` + `wasmtime-wasi`. Yang kita bangun sendiri hanya:

1. **Host API Nyawit**: kontrak WIT dan implementasinya di aplikasi.
2. **Sistem izin**: apa yang boleh disentuh tiap ekstensi.
3. **Registry dan distribusi**: katalog ekstensi mode Zed (lihat §4).
4. **SDK ekstensi**: crate `nyawit-extension-api` (padanan
   `zed_extension_api`) berisi trait `Extension`, makro
   `register_extension!`, dan tipe-tipe host.

Konsekuensi ukuran: binary aplikasi bertambah puluhan MB karena engine
WASM. Ekstensi hanya dimuat saat dipakai (lazy), tema dan ikon hanya data,
jadi performa harian tidak terasa. Angka pastinya diukur pada tahap fondasi
(§6 Tahap 0) sebelum lanjut.

### 1.2 Kontrak WIT berversi

Komunikasi host–guest memakai **WIT (WebAssembly Interface Types)** dan
WebAssembly Component Model, sama seperti Zed:

- Definisi antarmuka di `crates/nyawit-extension-api/wit/since_v0.1.0/`,
  `since_v0.2.0/`, dan seterusnya. Satu folder per versi API.
- Ekstensi menyatakan versi API yang dipakai di manifest; host memilih
  binding yang cocok. Ekstensi lama tetap jalan di aplikasi baru selama
  versi API-nya masih didukung.
- Target kompilasi ekstensi: `wasm32-wasip2`, menghasilkan komponen
  `.wasm`.
- Trait `Extension` di SDK punya hook dengan implementasi default kosong;
  ekstensi hanya mengisi hook yang dibutuhkan (mis. hanya tema tidak
  perlu kode sama sekali, lihat §3.1).

Aturan evolusi API: menambah hook/tipe baru boleh di versi minor; mengubah
atau menghapus yang sudah terbit tidak boleh — buat versi baru dan dukung
versi lama minimal dua rilis aplikasi.

### 1.3 Paket ekstensi

Satu ekstensi adalah folder/repo berisi:

```text
extension.toml        # manifest: id, nama, versi, versi API, izin diminta
src/lib.rs            # kode Rust (opsional untuk ekstensi data saja)
themes/               # tema (opsional)
icons/                # ikon pack (opsional)
snippets/             # snippet/template (opsional)
```

Hasil build registry adalah arsip berisi `extension.wasm` (bila ada kode),
`manifest.json`, dan aset data. Aplikasi mengunduh arsip, memeriksa
checksum, mengekstrak ke folder ekstensi lokal, dan memuatnya di sandbox.

### 1.4 Izin dan sandbox

Prinsipnya sama dengan pembatas MCP yang sudah ada: **ekstensi hanya bisa
menyentuh yang diizinkan, dan izin terlihat jelas oleh user.**

- Ekstensi berjalan di sandbox Wasmtime: tidak ada akses file, jaringan,
  atau proses kecuali lewat host API yang diizinkan.
- Manifest menyatakan izin yang diminta, misalnya:
  `collections.read`, `collections.write`, `network` (dengan daftar host),
  `variables.read`, `ui.panel`, `ui.component`. Saat instalasi, user
  melihat daftar izin dan menyetujui; izin baru pada update ekstensi harus
  disetujui lagi.
- **Secret tidak pernah keluar.** Ekstensi menerima nilai variabel biasa;
  variabel secret hanya bisa dirujuk sebagai `{{variabel}}` dan diisi oleh
  aplikasi saat kirim, sama seperti batas MCP. Nilai secret tidak masuk ke
  memori ekstensi.
- Ekstensi tidak bisa mengubah workspace, pengaturan MCP, atau izin
  ekstensi lain. Ranah tulis ekstensi dibatasi collection yang user
  izinkan, sejajar dengan model MCP.
- Batas sumber daya per panggilan: waktu CPU (fuel Wasmtime), memori
  maksimum, dan ukuran output. Ekstensi yang melebihi batas dihentikan
  dengan pesan jelas, aplikasi tidak ikut macet/crash.
- Setiap aksi ekstensi yang mengubah data dicatat di audit log yang sama
  dengan MCP, dengan nama ekstensi sebagai aktor.

### 1.5 Hubungan dengan MCP dan script

- MCP tetap satu-satunya jalur AI; ekstensi bukan jalur AI dan tidak bisa
  memberi AI akses baru.
- Script `bru.*` tetap untuk logika per-request. Ekstensi adalah paket
  terpasang dengan izin, versi, dan distribusi — bukan pengganti script.

## 2. Registry GitHub mode Zed

Meniru model Zed:

1. Repo registry `nyawit-dev/extensions` menjadi sumber kebenaran daftar
   ekstensi. Isinya rujukan ke repo tiap ekstensi (submodule/entri
   manifest), bukan kode ekstensinya sendiri.
2. CI registry menjalankan `nyawit-extension` CLI (kita bangun, padanan
   `extensions_cli` Zed): mengompilasi ekstensi ke `.wasm`, memvalidasi
   manifest dan izin, membuat arsip + `manifest.json` + checksum.
3. Katalog diterbitkan sebagai file statis (GitHub Pages) yang dibaca
   aplikasi: daftar ekstensi, versi, izin, checksum, URL arsip. Tanpa
   server berbayar.
4. Di aplikasi: menu Extensions menampilkan katalog, ekstensi terpasang,
   izin tiap ekstensi, dan tombol pasang/perbarui/hapus/nonaktifkan.
5. Ekstensi lokal (folder di disk) bisa dipasang untuk pengembangan
   sendiri tanpa lewat registry, dengan penanda jelas "lokal".

Keputusan terbuka soal registry ada di §7.

## 3. Cakupan fitur, ringan ke berat

Urutan ini yang disetujui Tuan, dari paling ringan sampai paling berat.
Tiap butir menyebut bentuk ekstensinya dan hook host yang dibutuhkan.

### 3.1 Tema warna dan font

- Ekstensi data saja, tanpa kode WASM: file tema menyatakan warna token
  aplikasi (canvas, surface, teks, aksen, method, status, editor), font,
  dan radius dasar.
- Muncul di pemilih tema yang sudah ada, berdampingan dengan 9 tema
  bawaan. Tema ekstensi tidak bisa mengubah layout.
- Hook host: tidak ada; aplikasi membaca data tema.

### 3.2 Ikon pack dan logo

- Ekstensi data: set ikon SVG untuk method HTTP, folder, request,
  collection, status response, dan logo collection/workspace.
- Ikon digambar aplikasi dengan warna tema; ekstensi menyumbang bentuk,
  bukan warna bebas, supaya tetap konsisten.
- Hook host: tidak ada.

### 3.3 Snippet, template request, dynamic variable

- Snippet script dan template request siap pakai yang muncul di palette
  dan menu New.
- Dynamic variable: fungsi WASM kecil yang menghasilkan nilai saat
  `{{nama}}` di-resolve, misalnya faker (nama, alamat, nomor telepon
  Indonesia), UUID format khusus, timestamp format perusahaan.
- Hook host: `dynamic-variable(name, args) -> value`. Tanpa jaringan
  kecuali izin `network` diberikan.

### 3.4 Auth custom dan tanda tangan request

- Skema auth baru yang muncul di tab Auth seperti auth bawaan: form
  field dinyatakan ekstensi, ekstensi menghitung header/query hasil akhir.
- Contoh: tanda tangan HMAC perusahaan, token dari layanan internal,
  enkripsi body sebelum kirim.
- Hook host: `auth-fields() -> [field]`, `apply-auth(request, fields) ->
  request`. Secret dirujuk `{{variabel}}`, tidak dilihat ekstensi.

### 3.5 Transform request/response dan validator

- Transform: ubah request sebelum kirim atau response sebelum tampil
  (mis. dekripsi response, rapikan format khusus).
- Validator/assertion custom: aturan kontrak yang hasilnya muncul di tab
  Tests seperti assertion bawaan.
- Hook host: `transform-request`, `transform-response`, `validate`.

### 3.6 Import/export format baru

- Importer: format file baru menjadi collection/request Nyawit (mis.
  format tool lain yang belum didukung).
- Exporter: collection menjadi format lain.
- Hook host: `import(bytes) -> collection`, `export(collection) ->
  bytes`. Berjalan di sandbox; file dipilih user lewat dialog aplikasi.

### 3.7 Code generator

- Generator bahasa/framework baru yang muncul di menu Generate Code,
  sejajar generator bawaan.
- Hook host: `generate(request, options) -> code`.

### 3.8 Notifikasi dan integrasi layanan

- Sesudah runner selesai atau request gagal: kirim notifikasi ke
  Slack/Telegram/webhook; sinkronisasi ke layanan lain; ambil token dari
  layanan perusahaan.
- Hook host: `on-run-finished(result)`, `on-request-finished(result)`,
  plus host API HTTP terbatas daftar host yang diizinkan user.

### 3.9 Panel, tab, dialog, dan menu custom (UI kontribusi)

Ekstensi tidak menggambar bebas. Seperti Zed, ekstensi **menyumbang ke
titik UI yang disediakan aplikasi**, dan aplikasi yang menggambarnya
dengan komponen serta tema aplikasi:

- Panel samping baru.
- Tab baru di area request atau response.
- Tombol toolbar dan item status bar.
- Item menu konteks (collection, folder, request) dan perintah palette.
- Dialog form: ekstensi menyatakan field, aplikasi menggambar form-nya.

Isi panel/tab dinyatakan sebagai pohon komponen deklaratif dari SDK
(teks, tombol, input, tabel, daftar); aksi user dikirim balik ke ekstensi
sebagai event. Dengan begitu UI ekstensi selalu konsisten, ikut tema, dan
tidak bisa menimpa UI aplikasi.

Hook host: `ui-contributions()`, `render-panel(id) -> component-tree`,
`on-ui-event(id, event)`.

### 3.10 Protokol baru dan mock handler

- Protokol kirim baru di luar HTTP/WebSocket/SSE/gRPC yang sudah ada,
  dengan form pengaturan dinyatakan ekstensi.
- Mock handler: ekstensi menjawab request mock dengan logika sendiri.
  Catatan: mock server sendiri masih ditunda atas keputusan Tuan; butir
  ini hanya dibuka bila mock dibangun.
- Hook host: `protocol-send`, `mock-handle`. Ini butir paling sensitif
  keamanan; izin jaringan dan daftar host wajib.

### 3.11 Komponen UI custom sepenuhnya

Tujuan akhir sesuai keinginan Tuan: user bisa custom sampai komponen.

- Aplikasi menyediakan **registry komponen**: button, input, tab, sidebar,
  panel, dialog, dan seterusnya, masing-masing dengan kontrak yang jelas
  (properti masuk, event keluar, token gaya yang boleh diubah) — pola yang
  sama dengan kontrak `ThemeStyleComponent` di launcher-tv.
- Ekstensi bisa: (a) mengubah gaya komponen (warna per state, radius per
  sudut, padding, ukuran, font, elevasi — sejalan kustomisasi dinamis
  nyawit-editor-components), dan (b) menyumbang varian komponen sendiri
  lewat pohon komponen deklaratif §3.9 yang menggantikan tampilan
  komponen itu, selama kontraknya dipenuhi.
- Komponen yang diganti ekstensi tetap memakai data dan aksi aplikasi;
  ekstensi tidak memegang state aplikasi.
- Bila ekstensi error atau dinonaktifkan, komponen kembali ke bawaan
  tanpa kehilangan data.

Ini butir paling berat karena registry komponen harus rapi dulu; dikerjakan
terakhir, sesudah titik kontribusi §3.9 terbukti.

## 4. SDK dan pengalaman pembuat ekstensi

- Crate `nyawit-extension-api`: trait `Extension`, makro
  `register_extension!`, tipe request/response/collection, builder pohon
  komponen UI, dan host API (HTTP terbatas, key-value store per ekstensi,
  log).
- Template repo ekstensi + contoh resmi untuk tiap tahap: tema, ikon,
  dynamic variable, auth, importer, panel.
- CLI `nyawit-extension`: `new`, `build`, `validate`, `pack` — dipakai
  pembuat ekstensi dan CI registry.
- Dokumentasi pembuat ekstensi berbahasa Indonesia, termasuk daftar izin
  dan batas sandbox.

## 5. Keamanan dan lisensi

- Sandbox Wasmtime + izin per ekstensi + secret tidak keluar (§1.4) adalah
  syarat rilis tiap tahap, bukan tambahan belakangan.
- Arsip ekstensi diverifikasi checksum dari katalog; ekstensi lokal
  ditandai jelas dan izinnya tetap ditampilkan.
- Lisensi: aplikasi dan library komponen GPL-3.0-or-later seperti
  sekarang. Ekstensi adalah komponen WASM terpisah yang berjalan di
  sandbox lewat antarmuka WIT; lisensi ekstensi ditentukan pembuatnya.
  Rumusan pastinya (pengecualian antarmuka ekstensi) perlu keputusan Tuan
  sebelum registry dibuka untuk publik — lihat §7.

## 6. Tahapan pengembangan

Satu tahap selesai dan teruji dulu sebelum tahap berikutnya; tiap tahap
punya ekstensi contoh resmi dan screenshot.

- **Tahap 0 — Fondasi.** Host Wasmtime, WIT v0.1.0, manifest + izin,
  pasang/hapus/nonaktifkan ekstensi lokal, menu Extensions dasar, ukur
  tambahan ukuran binary dan waktu muat. Belum ada hook fitur.
- **Tahap 1 — Data saja.** Tema (§3.1) dan ikon pack (§3.2). Tanpa kode
  WASM; membuktikan distribusi dan katalog.
- **Tahap 2 — Fungsi kecil.** Snippet/template/dynamic variable (§3.3),
  lalu auth custom (§3.4).
- **Tahap 3 — Transform dan format.** Transform/validator (§3.5),
  import/export (§3.6), codegen (§3.7).
- **Tahap 4 — Integrasi.** Notifikasi/integrasi (§3.8) dengan host API
  HTTP berdaftar host.
- **Tahap 5 — UI kontribusi.** Panel/tab/dialog/menu (§3.9) dengan pohon
  komponen deklaratif.
- **Tahap 6 — Protokol dan mock.** §3.10, hanya bila mock dibangun.
- **Tahap 7 — Komponen custom.** Registry komponen dan penggantian
  komponen (§3.11).
- **Registry publik** dibuka sesudah Tahap 2 terbukti dan keputusan
  lisensi (§7) diambil; sebelum itu katalog hanya ekstensi resmi Nyawit.

Validasi tiap tahap: tes host/izin/sandbox (ekstensi nakal ditolak),
ekstensi contoh jalan di aplikasi sungguhan, screenshot, dan audit ulang
sebelum dinyatakan selesai — standar yang sama dengan pekerjaan lain.

## 7. Keputusan yang perlu Tuan

1. **Lisensi ekstensi**: rumusan pengecualian antarmuka WIT supaya
   ekstensi pihak ketiga boleh lisensi apa pun, atau ekstensi wajib GPL?
2. **Registry**: repo `nyawit-dev/extensions` + katalog GitHub Pages
   seperti rencana §2, atau mulai dari katalog di dalam repo aplikasi?
3. **Bahasa ekstensi**: Rust saja dulu (seperti Zed), atau sekalian
   membuka bahasa lain yang bisa ke WASM (Go, JS) sejak awal?
4. **Izin jaringan**: daftar host per ekstensi disetujui user saat
   instalasi (rencana §1.4), atau ekstensi boleh minta host saat runtime?
5. **Urutan tahap**: setuju urutan §6, atau ada butir yang mau didahulukan
   (mis. auth custom Batamfast sebelum tema/ikon)?
6. **Mock**: butir §3.10 tetap menunggu keputusan mock server, atau mock
   sekalian masuk perencanaan ini?
7. **Nama SDK/CLI**: `nyawit-extension-api` dan `nyawit-extension`, atau
   nama lain?

## 8. Risiko dan batas yang diakui

- Ukuran binary naik puluhan MB karena Wasmtime; diukur di Tahap 0 dan
  dilaporkan sebelum lanjut.
- API WIT yang sudah terbit sulit diubah; karena itu versi dimulai 0.1.0
  dan hanya hook tahap berjalan yang diterbitkan.
- UI deklaratif §3.9/§3.11 tidak sebebas menggambar sendiri; itu harga
  untuk konsistensi tema dan keamanan, sama seperti Zed.
- Ekstensi dengan izin jaringan + tulis collection tetap bisa menyalahgunakan
  izin yang user berikan; mitigasinya izin terlihat, audit log, dan secret
  tidak pernah keluar.
