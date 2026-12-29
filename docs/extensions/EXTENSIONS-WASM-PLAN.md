# Perencanaan Sistem Ekstensi WASM Nyawit API

> **Catatan keputusan (2026-12-25): SDK ekstensi dibatalkan.** Pemilik
> proyek memutuskan tanpa SDK sama sekali: stub `crates/nyawit-extension-api`
> dan contoh yang bergantung padanya sudah dihapus. Kontraknya WIT terbuka
> + CLI packaging/validator; lihat `EXTENSION-STANDARD.md` §6 dan §13.
> Sebutan SDK di dokumen historis ini bukan rencana aktif.

Status: perencanaan, branch `feature-experimental`. Belum ada kode ekstensi
yang diterbitkan. Dokumen ini adalah peta pengembangan dari yang paling
ringan sampai paling berat, meniru model ekstensi Zed yang terbukti:
ekstensi ditulis (utamanya) dalam Rust, dikompilasi ke WebAssembly,
dijalankan di sandbox di dalam aplikasi, dan berkomunikasi dengan aplikasi
lewat kontrak antarmuka berversi.

Keputusan dasar yang sudah diambil Tuan:

- Ekstensi resmi memakai **WASM**, bukan Lua. Lua/script yang sudah ada
  tetap untuk script request (kini bahasa nyawit-engine), bukan untuk ekstensi.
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
- Script nyawit-engine tetap untuk logika per-request. Ekstensi adalah paket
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

## 9. Keputusan lanjutan Tuan (2026-12-23 malam)

Bagian ini mengikat dan memperbarui bagian sebelumnya bila berbeda.

### 9.1 Menu Extensions sendiri mode VS Code

- Extensions **bukan** halaman Settings. Ada ikon Extensions di rail
  sidebar, panel sendiri, kotak cari, daftar ekstensi, dan halaman detail
  di area utama — meniru pembagian VS Code. Command palette
  "Open Extensions" membuka panel yang sama.
- Panel punya tiga bagian: **Installed** (terpasang), **Marketplace**
  (katalog registry), dan **pasang manual** dari file/folder lokal untuk
  pengembangan. Pasang manual ditandai jelas "lokal".
- Halaman detail menampilkan: nama, id, publisher, versi, kategori,
  aplikasi tujuan, standar yang dipakai, izin, status aktif/nonaktif,
  label terverifikasi/resmi bila ada, dokumentasi Markdown (§9.4),
  tombol aktif/nonaktif, hapus, perbarui, pin versi, dan laporan bug.

### 9.2 Siklus hidup: tambah, aktif/nonaktif, hapus

- Ekstensi tidak hanya bisa dinonaktifkan: user bisa **menambah**
  (marketplace atau manual), **mengaktifkan/menonaktifkan**, dan
  **menghapus** ekstensi pihak ketiga.
- Ekstensi bawaan aplikasi tidak bisa dihapus, hanya dinonaktifkan.
- Menghapus ekstensi menghapus arsip, aset, dan data key-value ekstensi
  itu; data collection/workspace user tidak ikut terhapus. Konfirmasi
  hapus menyebut nama ekstensi dan data ekstensi yang ikut hilang.
- Tema/ikon identik dari publisher berbeda dibedakan id dan publisher;
  yang aktif hanya satu, sisanya tersimpan tidak dipakai.

### 9.3 Repo registry terpisah `nyawit-extensions`

- Registry adalah repo tersendiri, `nyawit-dev/nyawit-extensions`
  (menggantikan nama rencana lama `nyawit-dev/extensions` di §2).
  Repo ini menampung **daftar, metadata, dan CI validasi**, bukan kode
  semua ekstensi: kode tiap ekstensi tetap di repo pembuatnya.
- CI registry memvalidasi manifest, izin, standar per aplikasi (§9.5),
  dokumentasi, lalu membangun arsip `.wasm`/data + `manifest.json` +
  checksum + tanda tangan (§9.6) dan menerbitkan katalog statis yang
  dibaca aplikasi. Tanpa server berbayar.
- **Download hanya ekstensi yang dipilih.** User yang memasang satu
  ekstensi hanya mengunduh arsip ekstensi itu (`.wasm` bila ada,
  manifest, aset, dokumentasi) — repo registry dan ekstensi lain tidak
  ikut tertarik. Katalog yang dibaca aplikasi hanya daftar dan metadata
  ringan.

### 9.4 Dokumentasi Markdown dengan gambar dan preview

- Dokumentasi tiap ekstensi adalah file **Markdown** (`README.md`)
  yang boleh memuat gambar dan preview tampilan, supaya bisa tampil
  kaya di halaman detail Extensions mode VS Code.
- Gambar dokumentasi adalah aset paket/registry yang terverifikasi
  checksum; aplikasi tidak memuat gambar/tautan pelacak dari luar saat
  menampilkan dokumentasi. Tautan luar dibuka hanya atas klik user.
- README wajib memuat: fungsi, kategori, aplikasi tujuan, izin dan
  alasannya, contoh pakai, batasan, lisensi, dan cara laporan bug.
- Preview tema/ikon/komponen ditampilkan dari data ekstensi itu sendiri
  bila memungkinkan, bukan hanya screenshot, supaya preview jujur.

### 9.5 Sekat per aplikasi dan standar per aplikasi

- Registry **disekat per aplikasi tujuan**: Nyawit API, editor,
  launcher, dan aplikasi Nyawit lain masing-masing punya sekat katalog
  sendiri. Ekstensi menyatakan aplikasi tujuan di manifest; aplikasi
  hanya menampilkan dan memasang ekstensi untuk dirinya (ekstensi
  multi-aplikasi menyatakan daftar aplikasi tujuan secara eksplisit).
- Standar dibuat **per aplikasi**, karena tiap aplikasi beda kebutuhan:
  satu **standar inti bersama** (manifest, izin, sandbox, secret tidak
  keluar, tanda tangan/checksum, siklus hidup, dokumentasi) ditambah
  **standar khusus tiap aplikasi** (mis. Nyawit API: auth/import/
  transform; editor: tema/bahasa; launcher: widget). Standar dokumen
  ini (`EXTENSION-STANDARD.md`) adalah standar khusus Nyawit API di atas
  inti bersama.
- Manifest menyatakan standar dan versi standar yang dipakai; versi
  standar harus jelas supaya ekstensi lama tidak rusak saat aplikasi
  berubah. Katalog registry menyimpan standar mana yang dipakai tiap
  ekstensi dan CI memvalidasi terhadap standar itu.

### 9.6 Keamanan distribusi dan kepercayaan

- **Tanda tangan dan checksum**: arsip ekstensi ditandatangani registry/
  publisher dan diverifikasi checksum SHA-256 sebelum ekstrak; arsip
  yang gagal verifikasi ditolak, tidak dipasang sebagian.
- **Izin sebelum pasang**: daftar izin ditampilkan dan disetujui user
  sebelum instalasi selesai; izin baru pada update wajib persetujuan
  ulang sebelum aktif (sudah di §1.4, ditegaskan di sini).
- **Label terverifikasi**: ekstensi resmi Nyawit dan publisher
  terverifikasi diberi label jelas; ekstensi lokal/manual dan belum
  terverifikasi ditandai apa adanya, tidak menyamar.
- **Laporan bug ke pembuat**: halaman detail menyediakan jalur laporan
  bug ke repo pembuat ekstensi, dengan versi ekstensi, versi aplikasi,
  dan standar yang dipakai terisi otomatis — tanpa mengirim data
  pribadi atau secret.

### 9.7 Offline, update, rollback, pin, mode aman, statistik

- **Mode offline**: ekstensi terpasang tetap jalan tanpa jaringan;
  katalog marketplace terakhir yang terunduh tetap bisa dilihat dengan
  penanda waktu; pasang manual dari file tetap bisa.
- **Update otomatis dengan rollback**: update boleh otomatis hanya bila
  izin tidak bertambah dan verifikasi tanda tangan/checksum lulus;
  versi sebelumnya disimpan sampai versi baru terbukti jalan, dan user
  bisa rollback ke versi sebelumnya dari halaman detail.
- **Pin versi**: user bisa memin ekstensi ke versi tertentu; ekstensi
  terpin tidak di-update otomatis sampai pin dilepas.
- **Mode aman**: satu perintah menonaktifkan semua ekstensi pihak
  ketiga sekaligus (ekstensi bawaan tetap), untuk memastikan masalah
  berasal dari ekstensi atau bukan; keluar mode aman mengembalikan
  keadaan aktif/nonaktif sebelumnya.
- **Statistik tanpa data pribadi**: katalog boleh menampilkan jumlah
  pasang agregat dari registry; aplikasi tidak mengirim data pribadi,
  isi collection, atau telemetri pemakaian tanpa izin eksplisit user.

### 9.8 Tahapan tambahan

- Tahap fondasi (§6 Tahap 0) mencakup menu Extensions sendiri (§9.1)
  dan siklus hidup tambah/aktif/nonaktif/hapus (§9.2) untuk ekstensi
  bawaan dan lokal.
- Marketplace dan repo `nyawit-extensions` (§9.3) dibuka sesudah
  ekstensi contoh resmi terbukti dan keputusan lisensi diambil;
  dokumentasi Markdown/preview (§9.4), sekat dan standar per aplikasi
  (§9.5), tanda tangan/label/laporan bug (§9.6), serta offline/update/
  rollback/pin/mode aman/statistik (§9.7) adalah syarat marketplace
  publik, bukan tambahan belakangan.

## 10. Store, pilih versi, dan siklus hidup lengkap

Bagian ini memperluas §9.3/§9.7 dan mengikat bila berbeda. Contoh
formatnya ada di repo `nyawit-extensions` (`apps/nyawit-api/index.json`, katalog schema v1
JSON+TOML, shard per aplikasi, standar per aplikasi, README Markdown
dengan preview SVG, dan `validate.py`); contoh itu bukan store live —
paket dan tanda tangannya placeholder. Aturan normatifnya di
`EXTENSION-STANDARD.md` §21.

### 10.1 Add Store

- Store resmi `nyawit-extensions` adalah bawaan aplikasi dengan kunci
  penandatangan terpaku (pinned) di aplikasi.
- User bisa **Add Store** lain dari URL HTTPS atau file/folder lokal:
  deskriptor store (id, nama, publisher, index-url, aplikasi yang
  dilayani, kunci publik Ed25519 + fingerprint) diambil, ditampilkan,
  dan user mengonfirmasi kepercayaan secara eksplisit. Store tidak
  pernah ditambah diam-diam oleh ekstensi, collection, workspace,
  atau tautan.
- Store kustom belum terverifikasi secara default walau tanda
  tangannya valid kriptografis. Label terverifikasi/resmi hanya untuk
  store resmi dan publisher terverifikasi di dalamnya, atau
  fingerprint yang user cocokkan sendiri di luar aplikasi.
- Menghapus store menghentikan update dari store itu; ekstensi
  terpasang tidak ikut terhapus dan asal store-nya tetap tercatat.

### 10.2 Katalog schema v1 dan sekat per aplikasi

- Index akar (`index.json` kanonis, `index.toml` cermin identik)
  menyatakan store, waktu terbit/kedaluwarsa, dan shard per aplikasi
  beserta checksum shard. Aplikasi hanya mengunduh shard aplikasinya
  (`nyawit-api`, `editor`, `launcher`, dst.) dan arsip ekstensi yang
  dipilih — bukan repo registry, bukan ekstensi lain.
- Tiap ekstensi memuat publisher + status verified/official, kategori,
  `target-apps`, README/preview, jumlah pasang agregat, dan
  `versions[]` multi-versi: SemVer, channel stable/beta, yanked +
  alasan, changelog, `api-version`, standar per aplikasi,
  `min-app-versions`, izin, dan download (URL, SHA-256, ukuran,
  tanda tangan Ed25519).
- Ekstensi multi-aplikasi muncul di tiap shard tujuannya dengan id,
  versi, dan checksum sama persis.

### 10.3 Pilih versi dan Install v1

- Halaman detail punya pemilih versi; default `latest-stable` yang
  kompatibel. Beta dan versi lama dipilih eksplisit. Versi tidak
  kompatibel ditampilkan nonaktif dengan alasan; versi yanked tidak
  bisa dipasang baru.
- Sebelum install ditampilkan versi terpilih, changelog, izin dan
  selisihnya terhadap versi terpasang, kompatibilitas, ukuran,
  checksum, status tanda tangan, publisher, dan store asal.
- Install versi bukan terbaru berarti terpin ke versi itu, dan itu
  diberitahukan sebelum konfirmasi.
- Urutan install v1: unduh ke sementara → periksa ukuran + SHA-256 →
  verifikasi tanda tangan → cocokkan manifest paket dengan katalog
  (id, versi, izin, target-apps, standar) → persetujuan izin →
  ekstrak staging → pindah atomik. Gagal berarti dibuang utuh, versi
  lama tidak tersentuh, tidak ada instalasi sebagian.

### 10.4 Pin, update, rollback, uninstall

- Pin ke versi persis menghentikan update otomatis sampai dilepas;
  update manual tetap bisa dengan konfirmasi.
- Update otomatis hanya bila store/publisher sama, izin tidak
  bertambah, channel sama, tidak terpin, checksum + tanda tangan
  lulus. Selain itu manual, selisih izin ditampilkan, persetujuan
  ulang bila izin berubah.
- Versi sebelumnya disimpan sampai versi baru terbukti jalan;
  rollback dari halaman detail tanpa jaringan, dan hasil rollback
  terpin. Downgrade lewat pemilih versi sama perlakuannya, dengan
  peringatan data key-value mungkin tidak kompatibel mundur.
- Uninstall menghapus arsip, aset, cache, dan data key-value
  ekstensi itu saja (collection/workspace user aman), konfirmasi
  menyebut nama dan data yang hilang, tema/ikon/komponen aktif
  kembali ke bawaan dulu. Bawaan aplikasi hanya bisa dinonaktifkan.
  Schema v1 tanpa dependensi antar-ekstensi, jadi tidak berjenjang.

### 10.5 Verified, checksum, signature

Checksum membuktikan file sama dengan katalog; tanda tangan
membuktikan pemegang kunci yang dinyatakan; label terverifikasi
adalah keputusan kepercayaan. Ketiganya ditampilkan terpisah dan
tidak boleh dicampur. Rotasi kunci lewat `key-id` baru di index;
kunci tercabut masuk daftar pencabutan dan paketnya ditolak. Index
kedaluwarsa ditandai basi.

### 10.6 Offline dan mode aman

Offline: ekstensi terpasang tetap jalan, katalog cache terakhir
terlihat dengan penanda waktu/basi, install hanya dari cache/file
manual, kegagalan cek update jadi status bukan penghalang. Mode aman:
satu perintah (termasuk pilihan saat aplikasi dibuka) menonaktifkan
semua ekstensi pihak ketiga dan store kustom, bawaan tetap jalan,
banner selalu terlihat, keluar mengembalikan keadaan sebelumnya
persis.

### 10.7 Tahapan

Katalog resmi hidup di repo `nyawit-extensions`; aplikasi mengunduhnya dan ekstensi default otomatis diunduh saat pertama kali terpasang.
Add Store, pemilih versi, dan siklus hidup §10.3–§10.6 adalah syarat
marketplace publik bersama §9.8, bukan tambahan belakangan. Standar
editor/launcher di contoh masih draf dan baru mengikat sesudah
ditetapkan aplikasi masing-masing.
