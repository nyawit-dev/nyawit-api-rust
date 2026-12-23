# Standar Ekstensi Nyawit API / Nyawit API Extension Standard

Status: standar resmi v0.1, branch `feature-experimental`. Dokumen ini
pedoman wajib pengembang ekstensi Nyawit API. Kata **wajib**, **dilarang**,
dan **sebaiknya** dipakai dalam arti normatif. Rencana pengembangan ada di
[EXTENSIONS-WASM-PLAN.md](EXTENSIONS-WASM-PLAN.md); bila keduanya berbeda,
dokumen ini yang berlaku untuk pembuat ekstensi.

## 1. Prinsip

1. Ekstensi resmi berbentuk **WebAssembly (WASM)** yang berjalan di sandbox
   Wasmtime di dalam aplikasi, meniru model ekstensi Zed. Bukan Lua, bukan
   native library, bukan proses bebas.
2. Ekstensi hanya menyentuh yang diizinkan user. Izin terlihat sebelum
   instalasi dan tidak bisa naik diam-diam saat update.
3. **Secret tidak pernah keluar.** Ekstensi tidak pernah menerima nilai
   variabel secret; secret hanya dirujuk `{{variabel}}` dan diisi aplikasi
   saat kirim.
4. Ekstensi menyumbang ke titik yang disediakan aplikasi (tema, ikon,
   hook, panel, komponen). Ekstensi tidak menggambar bebas dan tidak
   memegang state aplikasi.
5. Ekstensi data (tema, ikon, snippet) tidak butuh build. Ekstensi kode
   di-build sekali oleh pembuatnya menjadi `.wasm`; user tinggal pasang,
   aplikasi tidak di-build ulang.

## 2. Kategori ekstensi

Satu ekstensi menyatakan satu kategori utama di manifest (`kind`), boleh
menyumbang kategori data tambahan.

| `kind` | Isi | Kode WASM | Izin khas |
| --- | --- | --- | --- |
| `theme` | Warna token, font, radius | Tidak | — |
| `icons` | Set ikon SVG method/folder/request/status, logo | Tidak | — |
| `snippets` | Snippet script, template request | Tidak | — |
| `dynamic-variable` | Fungsi penghasil nilai `{{nama}}` | Ya | `variables.read` |
| `auth` | Skema auth custom, tanda tangan request | Ya | `auth.sign` |
| `transform` | Transform request/response, validator | Ya | `collections.read` |
| `importer` / `exporter` | Format file baru | Ya | `collections.read/write` |
| `codegen` | Generator kode bahasa/framework | Ya | — |
| `integration` | Notifikasi, sinkronisasi layanan | Ya | `network` |
| `ui` | Panel, tab, dialog, menu, palette | Ya | `ui.panel` |
| `protocol` | Protokol kirim baru, mock handler | Ya | `network` |
| `component` | Gaya/varian komponen UI custom | Ya/data | `ui.component` |

Kategori baru hanya ditambah lewat versi API baru (§6), bukan karangan
pembuat ekstensi.

## 3. Struktur paket

```text
extension.toml        # manifest, wajib
src/lib.rs            # kode Rust, wajib untuk ekstensi kode
themes/*.json         # tema, opsional
icons/*.svg           # ikon, opsional
snippets/*.json       # snippet/template, opsional
README.md             # wajib: fungsi, izin, contoh pakai
LICENSE               # wajib
```

Hasil publikasi registry adalah arsip berisi `manifest.json`,
`extension.wasm` (bila ada kode), aset data, dan checksum SHA-256.
Aplikasi memeriksa checksum sebelum ekstrak.

## 4. Manifest `extension.toml`

```toml
id = "nyawit.example-auth"
name = "Example Auth"
version = "0.1.0"
api-version = "0.1.0"
kind = "auth"
description = "Tanda tangan request contoh untuk perusahaan."
author = "Nyawit Dev"
license = "MIT"
target-apps = ["nyawit-api"]
standard = "nyawit-api"
standard-version = "0.1"
permissions = ["auth.sign", "variables.read"]
```

Aturan:

- `id` wajib unik global, format `publisher.nama-ekstensi`, huruf kecil,
  angka, dan `-`. Id tidak boleh berubah sesudah terbit; ganti id berarti
  ekstensi baru.
- `version` wajib SemVer. Naik mayor untuk perubahan perilaku yang
  mematahkan, minor untuk fitur, patch untuk perbaikan.
- `api-version` wajib menyatakan versi kontrak WIT yang dipakai (§6).
  Ejaan lama `api_version` diterima host sebagai alias; penulisan baru
  wajib `api-version`.
- `author` dan `description` wajib terisi; `license` wajib identifier
  SPDX yang jelas (ekspresi `AND`/`OR` diterima) dan file `LICENSE`
  wajib disertakan dalam paket.
- `entry` wajib dinyatakan untuk kategori berkode (semua kecuali
  `theme`/`icons`/`snippets`, dan `component` yang boleh data): path
  relatif di dalam folder ekstensi menunjuk file `.wasm`.
- `permissions` wajib menyatakan **semua** izin yang dipakai, tidak lebih.
  Minta izin sekecil mungkin; review registry menolak izin berlebihan.
  Izin duplikat ditolak, dan izin di luar baris kategori pada matriks
  kind–izin ditolak host: `theme`/`icons`/`snippets`/`codegen` tanpa
  izin; `dynamic-variable` hanya `variables.read`; `auth` wajib
  `auth.sign` plus boleh `variables.read`; `transform`/`exporter`
  `collections.read` (+`variables.read`); `importer`
  `collections.write` (+`variables.read`); `integration` wajib
  `network` (+`collections.read`/`variables.read`); `ui` wajib
  `ui.panel` (+`variables.read`); `protocol` wajib `network`
  (+`variables.read`); `component` wajib `ui.component`.
- Nama dan deskripsi tidak boleh meniru ekstensi/aplikasi lain secara
  menyesatkan, dan tidak boleh memakai nama "Nyawit" kecuali ekstensi
  resmi Nyawit Dev.

## 5. Izin dan sandbox

Izin yang dikenal standar v0.1:

| Izin | Artinya |
| --- | --- |
| `collections.read` | Membaca collection yang user izinkan |
| `collections.write` | Menulis collection yang user izinkan |
| `variables.read` | Membaca variabel **non-secret** |
| `auth.sign` | Menghitung header/query auth dari request |
| `network` | HTTP lewat host API, hanya host yang user setujui |
| `ui.panel` | Menyumbang panel/tab/dialog/menu |
| `ui.component` | Mengubah gaya/varian komponen UI |

Aturan sandbox, tanpa kecuali:

- Tidak ada akses file, jaringan, proses, atau environment kecuali lewat
  host API sesuai izin. WASI file/network tidak diberikan.
- Nilai secret tidak masuk memori ekstensi dalam bentuk apa pun, termasuk
  lewat error, log, atau hasil transform. Input hook `sign-request`
  ter-redaksi host sebelum masuk guest: nilai header kredensial
  (`Authorization`, `Cookie`, header apa pun yang namanya memuat kata
  kredensial seperti `X-Custom-Api-Key`/`X-My-Token`, dan header
  api-key custom yang namanya dinyatakan aplikasi ke host), nilai
  parameter query **dan fragment** mirip token (`token`,
  `access_token`, `api_key`, `secret`, `password`, parameter api-key
  custom, dst.), seluruh userinfo URL (username ikut, karena sering
  berupa email/token), dan setiap kemunculan nilai secret yang dikenal
  host — mentah, percent-encoded, maupun form-encoded — diganti
  placeholder `{{redacted}}`. Secret dari semua lapisan variabel
  (environment, collection/folder, `process.env.*` dari `.env`)
  ditandai secret di sumber merge-nya, jadi tidak pernah masuk daftar
  variabel yang bisa dibaca guest dan selalu ikut ter-scrub.
  Placeholder itu bukan rujukan variabel dan tidak pernah di-resolve;
  header hasil guest yang nilainya mengandung placeholder di mana pun
  di-drop host (dan ditolak validator) agar placeholder tidak menimpa
  kredensial asli atau terkirim ke wire.
- Menyatakan izin di manifest bukan persetujuan user: host hanya memuat
  ekstensi berkode bila user menyetujui (grant) semua izin yang
  dinyatakan. Grant terikat set izin persis saat persetujuan dan
  tersimpan; manifest yang set izinnya berubah wajib persetujuan
  ulang — switch mati sampai user menyetujui set baru. Tidak ada
  jalur memuat modul tanpa manifest dan grant.
- Header hasil guest divalidasi host: maksimal 32, nama token RFC 9110,
  nilai tanpa CR/LF/kontrol dan tanpa placeholder `{{redacted}}`,
  duplikat case-insensitive ditolak, dan
  `Host`/`Content-Length`/`Transfer-Encoding`/`Connection` dilarang.
- Kegagalan guest pada hook yang user aktifkan bersifat fail-closed:
  pengiriman dibatalkan dengan pesan jelas, bukan terkirim tanpa
  tanda tangan diam-diam. Klaim permukaan hook harus jujur: ekstensi
  auth contoh saat ini hanya menandatangani request dari tab request,
  bukan runner/CLI/MCP/protokol lain.
  Modul guest adalah WASM biner (teks WAT ditolak) dengan batas ukuran
  yang ditetapkan host.
- Ekstensi tidak bisa mengubah workspace, pengaturan MCP, izin ekstensi
  lain, atau memberi AI akses baru. MCP tetap satu-satunya jalur AI.
- Batas per panggilan: fuel CPU, memori maksimum, ukuran output. Melebihi
  batas berarti panggilan dihentikan dengan pesan jelas; aplikasi tidak
  ikut macet.
- Aksi yang mengubah data dicatat di audit log dengan nama ekstensi.
- Izin baru pada update wajib persetujuan user lagi sebelum aktif.

## 6. Kontrak WIT dan versi API

- Kontrak host–guest adalah **WIT (WebAssembly Interface Types)**,
  definisi di `crates/nyawit-extensions/wit/since_v0.1.0/`, satu folder
  per versi API, meniru Zed.
- Target kompilasi ekstensi kode: `wasm32-unknown-unknown` untuk ABI inti
  v0.1 (export `memory`, `alloc`, dan hook kategori), bergerak ke
  `wasm32-wasip2` Component Model pada versi API berikutnya. Pembuat
  ekstensi mengikuti target yang dinyatakan versi API-nya.
- Menambah hook/tipe baru boleh di versi minor API. Mengubah atau
  menghapus yang sudah terbit dilarang; buat versi API baru dan dukung
  versi lama minimal dua rilis aplikasi.
- Hook yang tidak diisi memakai perilaku default kosong; ekstensi hanya
  mengisi hook kategorinya.
- Input/output hook adalah data terstruktur (JSON pada ABI inti v0.1,
  tipe WIT pada Component Model). Ekstensi dilarang mengandalkan format
  internal aplikasi di luar kontrak.

Hook v0.1:

| Hook | Kategori | Kontrak |
| --- | --- | --- |
| `sign-request` | `auth` | `{method,url,headers}` → `{headers}` |
| `dynamic-variable` | `dynamic-variable` | `{name,args}` → `{value}` |
| `transform-request` | `transform` | request → request |
| `transform-response` | `transform` | response → response |
| `validate` | `transform` | response → daftar hasil assertion |
| `import` / `export` | `importer`/`exporter` | bytes ↔ collection |
| `generate` | `codegen` | request → kode |
| `on-run-finished` | `integration` | hasil runner → — |
| `render-panel` / `on-ui-event` | `ui` | pohon komponen deklaratif ↔ event |

Host API v0.1: `get-variable` (non-secret saja), `log`. Host API jaringan,
key-value store per ekstensi, dan HTTP berdaftar host masuk versi API
berikutnya sesuai rencana tahap.

## 7. Tema, ikon, snippet (data saja)

- Tema menyatakan token warna aplikasi (canvas, surface, teks, aksen,
  method, status, editor), font, dan radius dasar dalam JSON. Tema tidak
  bisa mengubah layout.
- Ikon adalah SVG bentuk saja; warna mengikuti tema aplikasi. Ikon wajib
  terbaca pada ukuran 16px dan tidak membawa script/tautan luar.
- Snippet/template menyatakan nama, bahasa, dan isi. Snippet tidak boleh
  menyisipkan kredensial contoh yang menyerupai secret asli.
- Ekstensi data tetap wajib manifest, README, dan LICENSE.

## 8. Komponen UI custom

- Aplikasi menyediakan registry komponen (button, input, tab, sidebar,
  panel, dialog) dengan kontrak: properti masuk, event keluar, token gaya
  yang boleh diubah.
- Ekstensi `component` boleh mengubah gaya (warna per state, radius per
  sudut, padding, ukuran, font, elevasi) dan menyumbang varian lewat pohon
  komponen deklaratif, selama kontrak dipenuhi.
- Data dan aksi tetap milik aplikasi. Ekstensi error/dinonaktifkan berarti
  komponen kembali ke bawaan tanpa kehilangan data.

## 9. Penamaan dan identitas

- Id: `publisher.nama-ekstensi` (§4). Publisher adalah nama pembuat/organisasi
  yang konsisten di semua ekstensinya.
- Nama tampil singkat, deskripsi satu kalimat jujur soal fungsi dan izin.
- Tema/ikon identik dari pembuat berbeda dibedakan id dan publisher; yang
  aktif hanya satu, sisanya tersimpan tidak dipakai.
- Versi ekstensi dan versi API adalah dua hal berbeda dan keduanya wajib
  dinyatakan.

## 10. Lisensi

- Aplikasi dan library komponen GPL-3.0-or-later. Ekstensi adalah komponen
  WASM terpisah di sandbox lewat antarmuka WIT; lisensi ekstensi ditentukan
  pembuatnya dan wajib dinyatakan di manifest dan file `LICENSE`.
- Rumusan pengecualian antarmuka ekstensi final menunggu keputusan pemilik
  proyek sebelum registry publik dibuka; sampai itu registry hanya
  ekstensi resmi Nyawit. Pembuat ekstensi tidak boleh mengklaim lisensi
  aplikasi berubah karena ekstensinya.

## 11. Pengujian wajib

Sebelum publikasi, ekstensi wajib lulus:

1. Validasi manifest dan izin (`nyawit-extension validate`).
2. Build bersih ke target versi API-nya, tanpa warning yang disembunyikan.
3. Tes hook kategorinya, termasuk input kosong dan input rusak.
4. Tes sandbox: mencoba membaca secret, file, dan jaringan tanpa izin
   harus gagal dengan pesan jelas.
5. Tes batas: input besar dan loop panjang dihentikan fuel/memori, bukan
   menggantung aplikasi.
6. Untuk tema/ikon: screenshot terang dan gelap, ukuran sempit dan lebar.
7. Contoh pakai di README benar-benar jalan di aplikasi sungguhan.

Ekstensi yang gagal satu saja tidak diterbitkan.

## 12. Publikasi registry

Meniru Zed:

1. Repo registry `nyawit-dev/extensions` adalah sumber kebenaran daftar
   ekstensi; isinya rujukan repo tiap ekstensi, bukan kodenya.
2. CI registry menjalankan `nyawit-extension` CLI: build `.wasm`,
   validasi manifest/izin/tes standar ini, buat arsip + `manifest.json` +
   checksum.
3. Katalog diterbitkan sebagai file statis yang dibaca aplikasi: id,
   versi, kategori, izin, checksum, URL arsip.
4. Di aplikasi, menu Extensions menampilkan katalog dan ekstensi
   terpasang: pasang, perbarui, hapus, aktif/nonaktif, izin tiap ekstensi.
5. Ekstensi lokal dari folder disk boleh dipasang untuk pengembangan,
   ditandai jelas "lokal", izin tetap ditampilkan.
6. Update yang menambah izin, mengganti publisher, atau menurunkan versi
   API ditolak sampai user menyetujui ulang.

## 13. Contoh minimal

Ekstensi auth resmi contoh ada di `examples/extensions/example-auth/`:
manifest `nyawit.example-auth`, izin `auth.sign` + `variables.read`,
hook `sign-request` menambah header tanda tangan dari method dan URL,
membaca variabel non-secret lewat host API, dan tidak pernah melihat
secret. Ekstensi bawaan tema/ikon/snippet ada di crate
`nyawit-extensions` sebagai contoh kategori data.

## 14. Perubahan standar ini

Standar berubah lewat versi dokumen dan versi API. Perubahan yang
mematahkan ekstensi terbit wajib versi API baru (§6) dan masa dukungan
versi lama. Usulan kategori/izin/hook baru masuk lewat perencanaan di
branch `feature-experimental` dulu, bukan langsung ke registry.

## 15. Batasan wajib

Bagian ini mengikat semua kategori. Ekstensi yang melanggar satu saja
ditolak registry dan dinonaktifkan aplikasi.

### 15.1 Izin

- Ekstensi hanya boleh memakai izin yang dinyatakan di manifest dan
  disetujui user. Meminta izin di luar kebutuhan kategori dilarang.
- Izin tidak bisa naik diam-diam: update yang menambah izin wajib
  persetujuan user ulang sebelum aktif.
- Ekstensi dilarang mengubah izin ekstensi lain, pengaturan MCP, atau
  memberi AI/manusia akses baru lewat jalurnya.

### 15.2 Secret tidak keluar

- Nilai variabel secret tidak pernah masuk memori ekstensi: tidak lewat
  host API, input hook, error, log, hasil transform, atau audit log.
- Secret hanya dirujuk `{{variabel}}` dan diisi aplikasi saat kirim.
- Ekstensi dilarang meminta user menempel secret ke field ekstensi,
  menyimpannya, atau mengkodekannya ke output (termasuk base64/hex).

### 15.3 File dan jaringan dibatasi

- Tidak ada akses file bebas: ekstensi hanya menerima bytes yang dipilih
  user lewat dialog aplikasi (importer) dan mengembalikan bytes
  (exporter). Path disk user tidak diberikan ke ekstensi.
- Tidak ada jaringan bebas: hanya host API HTTP dengan izin `network`
  dan daftar host yang user setujui. Socket mentah, DNS bebas, dan
  proses eksternal dilarang.
- WASI file, network, dan environment tidak diberikan ke sandbox.

### 15.4 UI hanya titik kontribusi

- Ekstensi tidak menggambar bebas, tidak menimpa UI aplikasi, dan tidak
  memegang state aplikasi. UI ekstensi hanya panel, tab, dialog, menu,
  palette, status bar, dan varian komponen lewat registry komponen.
- Isi UI dinyatakan sebagai pohon komponen deklaratif; aplikasi yang
  menggambar dengan komponen dan tema aplikasi.
- Ekstensi error atau dinonaktifkan berarti UI kembali ke bawaan tanpa
  kehilangan data.

### 15.5 Performa dan ukuran

- Ekstensi hanya dimuat saat dipakai (lazy); tema/ikon/snippet hanya data.
- Batas per panggilan: fuel CPU, memori maksimum, dan ukuran output
  ditetapkan host. Melebihi batas berarti panggilan dihentikan dengan
  pesan jelas, aplikasi tidak ikut macet atau crash.
- Arsip ekstensi wajib wajar ukurannya untuk kategorinya; aset besar yang
  tidak perlu ditolak review registry.
- Ekstensi dilarang loop sibuk, polling tanpa izin, atau kerja latar
  yang tidak dinyatakan di manifest.

### 15.6 Versi WIT

- Ekstensi wajib menyatakan `api-version` dan hanya memakai hook/host API
  versi itu. Memakai permukaan di luar kontrak dilarang.
- Kontrak terbit tidak diubah/dihapus; perubahan mematahkan berarti versi
  API baru, versi lama didukung minimal dua rilis aplikasi.
- Target kompilasi mengikuti versi API (`wasm32-unknown-unknown` ABI inti
  v0.1, `wasm32-wasip2` Component Model berikutnya).

### 15.7 Yang dilarang

- Native library, proses bebas, shell, atau kode yang mengunduh dan
  menjalankan kode lain di luar sandbox.
- Membaca/menulis workspace di luar collection yang user izinkan,
  mengubah file `.git`, manifest workspace, atau environment secret.
- Meniru nama/id ekstensi lain, menyembunyikan izin, atau deskripsi
  menyesatkan soal fungsi dan data yang disentuh.
- Mengumpulkan data user, telemetri, atau pelacakan tanpa izin eksplisit
  yang dinyatakan di manifest dan README.
- Mengganti perilaku aplikasi inti (kirim request, simpan, Git, MCP)
  di luar hook kategori yang dinyatakan.

## 16. Menu, marketplace, dan siklus hidup

Bagian ini mengikat sejak standar v0.1 lanjutan (keputusan Tuan
2026-12-23 malam) dan memperbarui §12 bila berbeda.

### 16.1 Menu Extensions sendiri

- Extensions wajib tampil di **menu/panel sendiri mode VS Code** (ikon
  rail sidebar, panel, pencarian, halaman detail di area utama), bukan
  halaman Settings.
- Panel wajib punya bagian **Installed**, **Marketplace**, dan pasang
  manual dari file/folder lokal. Ekstensi manual ditandai "lokal".
- Halaman detail wajib menampilkan id, publisher, versi, kategori,
  aplikasi tujuan, standar dan versi standar, izin, status, label
  terverifikasi/resmi bila ada, dokumentasi Markdown (§17), serta aksi
  aktif/nonaktif, hapus, perbarui, pin versi, dan laporan bug.

### 16.2 Tambah, aktif/nonaktif, hapus

- User wajib bisa menambah, mengaktifkan/menonaktifkan, dan menghapus
  ekstensi pihak ketiga. Ekstensi bawaan aplikasi dilarang dihapus,
  hanya boleh dinonaktifkan.
- Hapus ekstensi menghapus arsip, aset, dan data key-value ekstensi itu
  saja; data collection/workspace user dilarang ikut terhapus.
  Konfirmasi hapus wajib menyebut nama ekstensi dan data yang hilang.

### 16.3 Registry `nyawit-extensions` dan download seperlunya

- Registry resmi adalah repo terpisah `nyawit-dev/nyawit-extensions`:
  daftar, metadata, dan CI validasi. Kode ekstensi tetap di repo
  pembuatnya; registry dilarang menumpuk kode semua ekstensi.
- Memasang ekstensi **hanya mengunduh arsip ekstensi yang dipilih**
  (`.wasm` bila ada, `manifest.json`, aset, dokumentasi). Repo registry
  dan ekstensi lain dilarang ikut tertarik ke mesin user. Katalog yang
  dibaca aplikasi hanya daftar dan metadata ringan.

## 17. Dokumentasi Markdown dan preview

- Dokumentasi ekstensi wajib **Markdown** (`README.md`) dan boleh memuat
  gambar serta preview; dokumentasi ditampilkan di halaman detail.
- README wajib memuat fungsi, kategori, aplikasi tujuan, izin dan
  alasannya, contoh pakai yang benar-benar jalan, batasan, lisensi, dan
  jalur laporan bug.
- Gambar dokumentasi wajib aset paket/registry terverifikasi checksum.
  Aplikasi dilarang memuat gambar/tautan pelacak luar saat menampilkan
  dokumentasi; tautan luar hanya dibuka atas klik user.
- Preview tema/ikon/komponen sebaiknya digambar dari data ekstensi itu
  sendiri, bukan hanya screenshot, supaya preview jujur.

## 18. Sekat per aplikasi dan standar per aplikasi

- Ekstensi wajib menyatakan **aplikasi tujuan** di manifest
  (`target-apps`, mis. `["nyawit-api"]`). Registry disekat per aplikasi
  (Nyawit API, editor, launcher, aplikasi Nyawit lain); aplikasi hanya
  menampilkan/memasang ekstensi untuk dirinya, kecuali ekstensi
  menyatakan multi-aplikasi secara eksplisit.
- Standar dibuat **per aplikasi**: standar inti bersama (manifest, izin,
  sandbox, secret tidak keluar, tanda tangan/checksum, siklus hidup,
  dokumentasi) ditambah standar khusus tiap aplikasi. Dokumen ini adalah
  standar khusus Nyawit API.
- Manifest wajib menyatakan standar dan versi standar yang dipakai
  (`standard`, `standard-version`). Versi standar wajib jelas; CI
  registry memvalidasi ekstensi terhadap standar yang dinyatakan, dan
  ekstensi lama tidak boleh rusak diam-diam saat standar berubah —
  perubahan mematahkan berarti versi standar/API baru (§6, §14).

## 19. Tanda tangan, izin sebelum pasang, label, laporan bug

- Arsip ekstensi wajib **ditandatangani** registry/publisher dan
  diverifikasi **checksum SHA-256** sebelum ekstrak. Verifikasi gagal
  berarti ditolak; dilarang memasang sebagian.
- Daftar izin wajib ditampilkan dan disetujui user **sebelum** instalasi
  selesai. Update yang menambah izin wajib persetujuan ulang (§5, §15.1).
- Ekstensi resmi Nyawit dan publisher terverifikasi wajib diberi
  **label terverifikasi** yang jelas; ekstensi lokal/belum terverifikasi
  wajib ditandai apa adanya dan dilarang menyamar sebagai resmi.
- Halaman detail wajib menyediakan **laporan bug ke pembuat** (repo
  pembuat), terisi versi ekstensi, versi aplikasi, dan standar yang
  dipakai — tanpa data pribadi dan tanpa secret.

## 20. Offline, update, rollback, pin, mode aman, statistik

- **Offline**: ekstensi terpasang wajib tetap jalan tanpa jaringan;
  katalog terakhir tetap bisa dilihat dengan penanda waktu; pasang
  manual dari file tetap bisa.
- **Update dan rollback**: update otomatis hanya boleh bila izin tidak
  bertambah dan tanda tangan/checksum lulus. Versi sebelumnya wajib
  disimpan sampai versi baru terbukti jalan, dan user wajib bisa
  rollback dari halaman detail.
- **Pin versi**: user boleh memin ekstensi ke versi tertentu; ekstensi
  terpin dilarang di-update otomatis sampai pin dilepas.
- **Mode aman**: aplikasi wajib menyediakan satu perintah menonaktifkan
  semua ekstensi pihak ketiga sekaligus (bawaan tetap jalan); keluar
  mode aman mengembalikan keadaan aktif/nonaktif sebelumnya.
- **Statistik tanpa data pribadi**: katalog boleh menampilkan jumlah
  pasang agregat dari registry. Aplikasi dan ekstensi dilarang mengirim
  data pribadi, isi collection, atau telemetri pemakaian tanpa izin
  eksplisit user yang dinyatakan di manifest dan README (§15.7).
