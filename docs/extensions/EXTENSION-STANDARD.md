# Standar Ekstensi Nyawit API / Nyawit API Extension Standard

Status: standar resmi v0.2 (mendukung dual-versi `0.1.x` core-WASM dan
`0.2.x` WebAssembly Component Model), branch `development`.
**Tidak ada SDK ekstensi Nyawit** (keputusan pemilik proyek): kontraknya
adalah WIT terbuka di §6 plus CLI packaging/validator di §13. Pembuat
ekstensi bebas memakai bahasa apa pun yang bisa menghasilkan WASM sesuai
versi API, dan membuat bindings sendiri dengan tooling WIT bahasanya.
Dokumen ini pedoman wajib pengembang ekstensi Nyawit API. Kata **wajib**,
**dilarang**, dan **sebaiknya** dipakai dalam arti normatif. Rencana
pengembangan ada di [EXTENSIONS-WASM-PLAN.md](EXTENSIONS-WASM-PLAN.md),
audit kesetaraan Zed di
[EXTENSIONS-ZED-CASE-AUDIT.md](EXTENSIONS-ZED-CASE-AUDIT.md), dan peta
kesenjangan VS Code di
[EXTENSIONS-VSCODE-GAP-ANALYSIS.md](EXTENSIONS-VSCODE-GAP-ANALYSIS.md);
bila keduanya berbeda, dokumen ini yang berlaku untuk pembuat ekstensi.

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

Satu ekstensi menyatakan kategori utama di manifest (`kind`) dan, ala Zed,
boleh menambahkan kapabilitas tambahan di `capabilities = [...]` dalam satu
paket yang sama (mis. `kind = "theme"`, `capabilities = ["icons", "snippets", "auth"]`).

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

Contoh valid (lolos `#[serde(deny_unknown_fields)]` pada `Manifest::from_toml`):

```toml
id = "nyawit.example-auth"
name = "Example Auth"
version = "0.1.0"
api-version = "0.2.0"
kind = "auth"
description = "Tanda tangan request contoh untuk perusahaan."
author = "Nyawit Dev"
license = "MIT"
permissions = ["auth.sign", "variables.read"]
entry = "example_auth.wasm"
```

Contoh paket multi-kapabilitas ala Zed:

```toml
id = "dev.contoh.bundle"
name = "Contoh Bundle"
version = "0.1.0"
api-version = "0.2.0"
kind = "theme"
capabilities = ["icons", "snippets", "auth"]
description = "Satu paket berisi tema, ikon, snippet, dan signer auth."
author = "Contoh Dev"
license = "MIT"
permissions = ["auth.sign", "variables.read"]
entry = "bundle.wasm"
themes = ["themes/dark.json"]
icon-themes = ["icons/pack.json"]
snippets = "snippets/api.json"
```

> *Catatan implementasi:* `target-apps`, `standard`, dan `standard-version`
> saat ini hidup di metadata katalog registry (`index.json`), **belum** di
> `extension.toml` (`Manifest` memakai `deny_unknown_fields`). Jangan
> tambahkan ketiga field tersebut ke `extension.toml` sebelum versi manifest
> berikutnya membukanya.

Aturan:

- `id` wajib unik global, format `publisher.nama-ekstensi`, huruf kecil,
  angka, dan `-`. Id tidak boleh berubah sesudah terbit; ganti id berarti
  ekstensi baru.
- `version` wajib SemVer. Naik mayor untuk perubahan perilaku yang
  mematahkan, minor untuk fitur, patch untuk perbaikan.
- `api-version` wajib menyatakan versi kontrak WIT yang dipakai (§6).
  Host saat ini mendukung **`0.1.x`** (legacy core-WASM), **`0.2.x`**, dan
  **`0.3.x`** (WebAssembly Component Model; v0.3 adalah superset v0.2,
  §6). Versi minor di luar itu (mis. `0.4.x`) ditolak sampai kontrak dan
  linker-nya benar-benar ada di host. Ejaan lama `api_version` diterima host
  sebagai alias; penulisan baru wajib `api-version`.
- `author` dan `description` wajib terisi; `license` wajib identifier
  SPDX yang jelas (ekspresi `AND`/`OR` diterima) dan file `LICENSE`
  wajib disertakan dalam paket.
- `capabilities` (opsional) menambahkan kategori ekstra di luar `kind`.
  Path payload data opsional dapat dinyatakan lewat `themes` (default
  `["theme.json"]`), `icon-themes` (default `["icons.json"]`), dan
  `snippets` (default `"snippets.json"`). Semua path wajib relatif di dalam
  folder ekstensi tanpa `..` atau root absolut.
- `commands`, `settings`, dan `views` (opsional) menyediakan *static
  contribution points* ala VS Code langsung di manifest (`[[commands]]`
  dengan `id`/`title`/`category?`, `[[settings]]` dengan
  `key`/`title`/`type` ∈ `string|bool|number|select`/`default?`, dan
  `[[views]]` dengan `id`/`title`/`location`). Semua id/key wajib unik dan
  tidak boleh kosong. `location` view memilih dock panel bebas:
  `sidebar` (dock kanan, default), `panel` (dock bawah), `tab` (area
  utama), atau `dialog` (modal); alias lama `right`/`bottom`/`workspace`/
  `modal` diterima, location lain ditolak. Rancangan lengkapnya di
  `docs/PLUGIN-PANEL.md`, contohnya di `examples/extensions/panel-demo/`.
- Untuk scaffolding, kompilasi, validasi, packaging `.nyawit-ext`,
  inspeksi, serta keygen/tanda tangan Ed25519 tersedia CLI pengembang
  `nyawit-ext-cli` (`new`, `build`, `validate`, `package`, `inspect`,
  `keygen`, `sign`).
- `entry` wajib dinyatakan bila **salah satu** kapabilitas (`kind` atau
  `capabilities`) adalah kategori berkode (semua kecuali
  `theme`/`icons`/`snippets`, dan `component` yang boleh data): path
  relatif di dalam folder ekstensi menunjuk file `.wasm`.
- `permissions` wajib menyatakan **semua** izin yang dipakai, tidak lebih.
  Minta izin sekecil mungkin; review registry menolak izin berlebihan.
  Izin duplikat ditolak, dan izin harus berada di **union** baris kategori
  dari `kind` + `capabilities` pada matriks kind–izin, sementara setiap
  izin wajib dari setiap kapabilitas yang dideklarasikan harus tercantum:
  `theme`/`icons`/`snippets`/`codegen` tanpa izin; `dynamic-variable` hanya
  `variables.read`; `auth` wajib `auth.sign` plus boleh `variables.read`;
  `transform`/`exporter` `collections.read` (+`variables.read`); `importer`
  `collections.read`/`collections.write` (+`variables.read`, agar bisa
  menggabung ke collection tujuan); `integration` wajib `network`
  (+`collections.read`/`collections.write`/`variables.read` — kombinasi
  ketiganya sah dalam satu kind karena command `run-action` sinkronisasi
  memang mengambil dari layanan luar, membaca collection ter-scope, lalu
  menulis hasilnya kembali; izin di luar baris kind, mis. `auth.sign`
  untuk `integration` atau `network` untuk `importer`, tetap ditolak, dan
  setiap izin yang dinyatakan tetap wajib persetujuan user); `ui` wajib `ui.panel`
  (+`variables.read`); `protocol` wajib `network` (+`variables.read`);
  `component` wajib `ui.component`.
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
  tanda tangan diam-diam. Berlaku untuk semua hook jalur kirim:
  ekstensi `auth` yang enabled tetapi rusak/karantina/di luar grant
  membatalkan kirim (tidak terkirim tanpa tanda tangan), ekstensi
  `transform` yang rusak membatalkan kirim (tidak terkirim apa
  adanya), token `{{$ext.…}}` yang tidak bisa di-resolve — termasuk
  karena tidak ada ekstensi `dynamic-variable` aktif, guest gagal
  dimuat, atau guest gagal — adalah error terlihat, bukan literal
  token yang terkirim. Output `dynamic-variable` yang mengandung
  placeholder `{{…}}` ditolak host, jadi guest tidak bisa menyisipkan
  rujukan variabel secret untuk diisi aplikasi. Scheme protokol
  non-standar tanpa ekstensi `protocol` aktif juga error eksplisit,
  bukan diam-diam dikirim sebagai HTTP. Menonaktifkan ekstensi yang
  rusak adalah cara user menyatakan hook itu memang tidak dipakai.
- Redaksi secret berlaku di semua hook yang menerima request/response
  **dan collection**, bukan hanya `sign-request`: `transform` (request dan response),
  `validate`, `codegen`, dan `protocol` menerima salinan ter-redaksi
  yang sama — header kredensial, parameter token, userinfo URL,
  nilai secret yang dikenal host (dari variabel secret environment
  dan kredensial auth yang sudah ter-resolve: Bearer, API key, Basic,
  cookie, JWT, OAuth, digest, NTLM, AWS SigV4, OAuth1), serta literal
  secret yang diketik langsung di body pada field bernama kredensial
  (JSON/form `password`, `api_key`, `token`, dst., baris
  `X-Api-Key: …`, dan token inline `Bearer …`/`Basic …`) diganti
  `{{redacted}}` sebelum masuk guest. Response yang diberikan ke
  `transform-response`/`validate` juga ter-redaksi (`Set-Cookie` dan
  field kredensial body ikut), jadi hasil transform yang ditampilkan
  bisa memuat `{{redacted}}`. Variabel non-secret yang nilainya
  mengandung nilai secret ditandai secret (taint) dan tidak diberikan
  ke guest. Literal berbentuk kredensial yang tidak dikenal siapa pun —
  tidak di environment dan tidak di field bernama kredensial, mis.
  `{"catatan": "ghp_…"}`, header `X-Custom: eyJ…`, `?data=AKIA…` — juga
  ter-redaksi berdasarkan bentuknya (blok private key PEM, prefiks token
  umum seperti `ghp_`/`github_pat_`/`glpat-`/`xoxb-`/`sk-ant-`/
  `sk_live_`/`AKIA`/`AIza`/`ya29.`/`npm_`/`hf_`, JWT tiga segmen, dan
  nilai acak ≥40 karakter berentropi tinggi yang mencampur huruf
  kecil/besar/angka); data biasa (nama, kota, angka, tanggal, email, URL,
  UUID, hash hex) tidak ikut ter-redaksi. Secret literal pendek atau
  berentropi rendah di nama tak mencurigakan (kata sandi manusia, kunci
  hex 32 karakter) tetap tidak bisa dibedakan dari data biasa hanya dari
  bentuknya. Tidak ada izin yang membuka secret polos ke guest.
- `exporter` menerima collection JSON yang **sudah ter-redaksi host**
  dengan aturan yang sama (`redact_collection_json`): field bernama
  kredensial, variabel bertanda secret (`secret: true`,
  `type: "secret"`, map/daftar `secret_variables`), dan setiap
  kemunculan nilai secret yang dikenal host di string mana pun
  (deskripsi, script, body, URL) diganti `{{redacted}}`; nilai yang
  sudah berupa placeholder `{{variabel}}` tetap. Input yang bukan
  JSON collection valid **ditolak**, bukan diteruskan mentah ke
  guest (fail-closed), dan output guest yang memuat nilai secret
  yang dikenal host ditolak. **Tidak ada sakelar include-secrets**
  pada jalur exporter: pilihan include-secrets dialog export hanya
  berlaku untuk exporter bawaan aplikasi, tidak pernah untuk guest.
  Aturan yang sama berlaku untuk `collection-get-json` v0.3: akses
  collection ter-scope bukan akses secret.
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

- Kontrak host–guest adalah **WIT (WebAssembly Interface Types)**, satu
  folder per versi API di `crates/nyawit-extensions/wit/`, meniru Zed:
  - `wit/since_v0.1.0/nyawit.wit` — kontrak **ABI inti (legacy)**, dijalankan
    oleh `src/host.rs` (`AuthExtension`).
  - `wit/since_v0.2.0/nyawit.wit` — kontrak **WebAssembly Component Model**,
    dijalankan oleh `src/component_host.rs`.
  - `wit/since_v0.3.0/nyawit.wit` — kontrak Component Model **superset
    v0.2**: semua world kategori v0.2 ada dengan export yang sama,
    antarmuka host menambah storage KV terisolasi, HTTP allowlist
    domain, akses collection ter-scope, dan audit; ditambah world
    generik `v03-extension` (`run-action`) untuk command ekstensi.
    World kategori dijalankan `src/component_host.rs`, world
    `run-action` oleh `src/v03_host.rs` (`V03Extension`,
    `load_v03_from_dir`).
- Dispatcher memilih host/linker secara otomatis berdasarkan
  `api-version` manifest (`VersionedAuthExtension` untuk `auth`,
  dispatch per world di component host untuk kategori lain): modul
  `0.1.x` dimuat sebagai core module (`\0asm\x01\0\0\0`), modul
  `0.2.x`/`0.3.x` dimuat sebagai Component (`\0asm\x0d\0\x01\0`)
  pada world kontraknya masing-masing. Versi di luar
  `0.1.x`/`0.2.x`/`0.3.x` ditolak (`UnsupportedApiVersion`).
- Target kompilasi ekstensi kode:
  - `api-version = "0.1.x"`: `wasm32-unknown-unknown` (export `memory`,
    `alloc`, dan `sign_request` JSON).
  - `api-version = "0.2.x"` / `"0.3.x"`: `wasm32-wasip2` / Component
    Model, **tanpa import WASI**. Tidak ada SDK Nyawit: generate
    bindings dari file WIT versi yang dinyatakan manifest dengan
    tooling bahasa masing-masing (mis. `wit-bindgen` untuk Rust,
    `componentize-py` untuk Python, `jco` untuk JavaScript) lalu
    implementasikan world kategorinya (atau world `v03-extension`
    untuk command `run-action` pada `0.3.x`).
- Menambah hook/tipe baru boleh di versi minor API. Mengubah atau
  menghapus yang sudah terbit dilarang; buat versi API baru dan dukung
  versi lama minimal dua rilis aplikasi.
- Hook yang tidak diisi memakai perilaku default kosong; ekstensi hanya
  mengisi hook kategorinya.
- Input/output hook adalah data terstruktur (JSON pada ABI inti v0.1,
  tipe WIT bertipe kuat pada Component Model v0.2/v0.3). Ekstensi dilarang
  mengandalkan format internal aplikasi di luar kontrak.

Hook yang direncanakan / aktif:

| Hook | Kategori | Status Host | Kontrak |
| --- | --- | --- | --- |
| `sign-request` | `auth` | **Aktif** (`0.1.x`, `0.2.x` & `0.3.x`, wired di GUI & Runner, E2E verified) | `{method,url,headers}` → `{headers}` |
| `dynamic-variable` | `dynamic-variable` | **Aktif** (`0.2.x`/`0.3.x`, wired di send path, E2E verified) | `{name,args}` → `{value}` |
| `transform-request` | `transform` | **Aktif** (`0.2.x`/`0.3.x`, wired di send path, E2E verified) | request (redacted) → request |
| `transform-response` | `transform` | **Aktif** (`0.2.x`/`0.3.x`, wired di `HttpResponse`, E2E verified) | response → response |
| `validate` | `transform` | **Aktif** (`0.2.x`/`0.3.x`, wired ke tab Tests, E2E verified) | response → daftar hasil assertion |
| `import` / `export` | `importer`/`exporter` | **Aktif** (`0.2.x`/`0.3.x`, wired di dialog Import/Export, E2E verified) | bytes ↔ collection JSON (ter-redaksi ke guest) |
| `generate` | `codegen` | **Aktif** (`0.2.x`/`0.3.x`, wired di CodegenDialog, E2E verified) | request (redacted) → kode |
| `on-run-finished` | `integration` | **Aktif** (`0.2.x`/`0.3.x`, wired di Runner, E2E verified) | hasil runner → — |
| `render-view` / `on-ui-event` | `ui` | **Aktif** (`0.2.x`/`0.3.x`, panel + event loop di detail ekstensi, E2E verified) | pohon komponen deklaratif (arena) ↔ event |
| `send-protocol` | `protocol` | **Aktif** (`0.2.x`/`0.3.x`, wired untuk scheme non-HTTP/WS/gRPC, E2E verified) | request (redacted) → response |
| `render-component` / `on-component-event` | `component` | **Aktif** (`0.2.x`/`0.3.x`, slot `status.badge` terpasang di status bar, E2E verified) | pohon komponen deklaratif ↔ event |

Host API yang aktif:
- `v0.1.0`: `env.get_variable` (non-secret saja, dibatasi `variables.read`).
- `v0.2.0`: `host.get-variable` (non-secret saja, dibatasi `variables.read`)
  dan `host.log(level, message)` (masuk ring buffer diagnostik per ekstensi
  maks. 100 entri lewat `recent_extension_logs` / `clear_extension_logs`,
  ditampilkan di halaman detail ekstensi).
- `v0.3.0` (`wit/since_v0.3.0/nyawit.wit`; world kategori di
  `component_host.rs`, world `run-action` di `v03_host.rs`):
  `storage` (KV terisolasi per ekstensi, maks. 512 key / 64 KiB/nilai;
  tersedia di hook kategori bila ekstensi dimuat dari disk, root
  `extension-storage` di samping folder `extensions`),
  `http_allowlist` (HTTPS-only, blokir loopback/IP privat), scoped
  `collections` (JSON ter-redaksi, §5), dan `audit` (ring buffer audit
  mutasi). `http-request` dan akses collection **fail-closed di hook
  kategori** — tidak ada allowlist/scope user yang diberikan untuk
  panggilan hook, dan host tidak mengarangnya; keduanya hidup di
  world `run-action`, tempat aplikasi memberikan allowlist domain dan
  daftar collection ter-scope secara eksplisit per panggilan.
  `run-action` sendiri terikat manifest + grant saat dimuat lewat
  `load_v03_from_dir` dan ter-batas ukuran action/payload/hasil.
- Dukungan CLI, Palette & DX: `[[commands]]` dari ekstensi aktif tampil
  live di Command Palette (`> ...`); `nyawit-cli run` mendukung
  `--extensions-dir` & `--safe-mode` (`auth` & `dynamic-variable`,
  fail-closed); `trust.rs` menyediakan policy
  `schema_version`/`expires_at`/`revoked_keys`, channel `stable`/`beta`,
  pinned Ed25519 custom store, dan aturan auto-update store kustom;
  `dx.rs` menyediakan `CrashGuard`, `DevWatcher`, cache arsip rollback
  offline, dan tombol *Report bug* terisi otomatis. (Auto Safe Mode
  crash-loop dari `CrashGuard` belum terbukti terpasang di startup GUI;
  jangan mengandalkannya.)

Host API jaringan berdaftar host, key-value store per ekstensi, dan
collections scoped adalah permukaan v0.3 di atas; perluasan berikutnya
masuk versi API baru sesuai rencana tahap.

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

1. Validasi manifest dan izin (`nyawit-ext-cli validate <DIR>`).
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
2. CI registry menjalankan `nyawit-ext-cli`: build `.wasm`,
   validasi manifest/izin/tes standar ini, buat arsip + `manifest.json` +
   checksum.
3. Katalog diterbitkan sebagai file statis yang dibaca aplikasi: id,
   versi, kategori, **kapabilitas** (`capabilities` per versi, di luar
   `kind` utama), izin, checksum, URL arsip. Kapabilitas yang tidak
   dinyatakan katalog tidak akan disetujui aplikasi (§21.3): paket
   yang manifestnya menyatakan kapabilitas di luar katalog ditolak
   saat install dan tidak aktif saat aktivasi. Entri katalog lama
   yang **tidak menyatakan** `capabilities` sama sekali dibaca
   sebagai persetujuan `kind` utama saja: ekstensi sah satu-kind
   (termasuk dari registry resmi) tetap bisa dipasang, tetapi paket
   multi-kapabilitas di balik entri lama itu ditolak dengan pesan
   yang menyebut perbaikan registry-nya — nyatakan `capabilities`
   per versi — dan tidak pernah diperlebar diam-diam. Ekstensi
   default yang terpasang otomatis tanpa dialog persetujuan hanya
   boleh satu-kind; default yang tumbuh kapabilitas tambahan wajib
   lewat install manual yang menampilkan dan menyetujui kapabilitas
   itu.
4. Di aplikasi, menu Extensions menampilkan katalog dan ekstensi
   terpasang: pasang, perbarui, hapus, aktif/nonaktif, izin tiap ekstensi.
5. Ekstensi lokal dari folder disk boleh dipasang untuk pengembangan,
   ditandai jelas "lokal", izin tetap ditampilkan.
6. Update yang menambah izin **atau kapabilitas**, mengganti publisher,
   atau menurunkan versi API ditolak sampai user menyetujui ulang.

## 13. Contoh minimal, kontrak WIT, dan CLI packaging/validator

Tidak ada SDK. Yang disediakan proyek adalah kontrak WIT terbuka
(`crates/nyawit-extensions/wit/since_v0.1.0/`, `since_v0.2.0/`, dan
`since_v0.3.0/`) dan
CLI pengembang `nyawit-ext-cli` (crate `crates/nyawit-ext-cli`).
Alur membuat ekstensi kode:

1. `nyawit-ext-cli new <DIR> --id <publisher.nama> --name <Nama>
   --kind <kind> [--author …] [--license <SPDX>]` membuat
   `extension.toml`, `README.md`, `LICENSE`, dan payload data/starter
   sesuai kategori. Manifest hasil scaffold sudah divalidasi.
2. Implementasikan world WIT kategori itu dengan bahasa pilihan
   sendiri: generate bindings dari file `.wit` versi API yang
   dinyatakan manifest, tanpa import WASI, lalu build komponen WASM
   (target §6) menjadi file `entry` di manifest (mis.
   `extension.wasm`). Untuk proyek Rust, `nyawit-ext-cli build <DIR>`
   adalah jalan pintas `cargo build --target wasm32-wasip2 --release`
   lalu menyalin artefak `.wasm` ke path `entry`; bahasa lain memakai
   build tool-nya sendiri dan menaruh hasil di path yang sama.
3. `nyawit-ext-cli validate <DIR>` adalah validator resmi: manifest
   (field, id, versi, `api-version`, kind + `capabilities`, matriks
   izin, path payload), payload tema/ikon/snippet, dan file `entry`
   (ada, tidak kosong, magic WASM). Lolos validator wajib sebelum
   packaging; validator yang sama dipakai aplikasi saat install.
4. `nyawit-ext-cli package <DIR> [-o <FILE.nyawit-ext>]` memvalidasi
   dulu, lalu membuat arsip `.nyawit-ext` (tar.gz) berisi folder
   ekstensi dan mencetak ukuran + SHA-256-nya; checksum itulah yang
   dinyatakan katalog. `nyawit-ext-cli inspect
   <FILE.nyawit-ext>` membaca manifest di dalam arsip dan mencetak
   id/nama/versi/kind/lisensi/ukuran/SHA-256 tanpa memasangnya.
5. `nyawit-ext-cli keygen <OUT_DIR>` membuat pasangan kunci Ed25519
   dan `nyawit-ext-cli sign <FILE> --key <PRIVATE_KEY_FILE>` mencetak
   tanda tangan base64 untuk dinyatakan di katalog. Kunci privat
   tidak pernah masuk paket atau repo.
6. Katalog registry wajib menyatakan untuk tiap versi: `kind`,
   `capabilities` (kapabilitas tambahan di luar `kind`, boleh kosong
   tetapi **wajib dinyatakan eksplisit** untuk entri baru), dan
   `permissions` persis seperti manifest paket. Aplikasi
   menampilkan kapabilitas + izin itu di dialog persetujuan dan
   menolak paket yang manifestnya menyatakan lebih (§21.3). Entri
   lama tanpa `capabilities` tetap dibaca aman sebagai satu-kind
   saja (bukan sebagai izin kapabilitas ekstra), jadi registry
   lama tidak mematahkan ekstensi satu-kind yang sah, dan paket
   multi-kapabilitas tidak bisa menyelinap lewat entri lama.
- Ekstensi auth contoh v0.1 (core-WASM):
  `crates/nyawit-extensions/examples/extensions/example-auth/`
  (manifest `nyawit.example-auth`, izin `auth.sign` + `variables.read`,
  hook `sign-request` menambah header tanda tangan dari method dan URL,
  membaca variabel non-secret lewat host API, dan tidak pernah melihat
  secret).
- Ekstensi default tema, ikon, snippet, dan auth diunduh dari repo
  registry resmi `nyawit-dev/nyawit-extensions` (tidak lagi dibundel di
  dalam crate aplikasi).
- Saat Safe Mode aktif (toggle UI atau flag CLI `--safe-mode`) tidak
  ada ekstensi yang enabled — termasuk ekstensi bawaan/default —
  dan aplikasi tidak mengunduh atau mendaftarkan ekstensi default
  dalam keadaan aktif. Pilihan enabled user tidak diubah; keluar
  Safe Mode mengembalikan keadaan sebelumnya. Payload corrupt oleh
  health check juga tidak pernah dieksekusi.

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
  `0.1.x`, `wasm32-wasip2` Component Model `0.2.x` tanpa import WASI).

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
  semua ekstensi sekaligus, termasuk bawaan/default, tanpa mengunduh
  atau mendaftarkan default aktif; keluar mode aman mengembalikan
  keadaan aktif/nonaktif sebelumnya.
- **Statistik tanpa data pribadi**: katalog boleh menampilkan jumlah
  pasang agregat dari registry. Aplikasi dan ekstensi dilarang mengirim
  data pribadi, isi collection, atau telemetri pemakaian tanpa izin
  eksplisit user yang dinyatakan di manifest dan README (§15.7).

## 21. Store, pilih versi, install, dan siklus hidup

Bagian ini mengikat dan memperbarui §12/§16–§20 bila berbeda. Format
katalog live berada di repo `nyawit-extensions` (`apps/nyawit-api/index.json`).

> *Status implementasi §21:* Store resmi dengan kunci Ed25519 terpaku
> (`nyawit-dev-2026`), verifikasi SHA-256 + Ed25519 sebelum download,
> tar hardening, offline `CatalogCache`, fetch katalog store kustom
> (unverified, checksum saja), health check + Repair, auto-update resmi
> 6 jam, dev/local extension, Safe Mode UI + CLI `--safe-mode`, dan
> pembersihan staging yatim **sudah aktif**. Item berikut masih **target
> standar berikutnya**: deskriptor `Add Store` + Ed25519 key pinning untuk
> store kustom, `schema-version`/expiry/key revocation pada index, channel
> `beta`, `min-app-versions`, rollback offline tanpa download ulang, serta
> laporan bug otomatis terisi di halaman detail.

### 21.1 Add Store

- Store resmi adalah bawaan aplikasi; kunci penandatanganannya
  terpaku (pinned) di aplikasi. User boleh **Add Store** dari URL
  HTTPS atau file/folder lokal yang menunjuk deskriptor store: id,
  nama, publisher, `index-url`, aplikasi yang dilayani, kunci publik
  Ed25519, dan fingerprint kunci.
- Aplikasi wajib menampilkan nama store, publisher, aplikasi yang
  dilayani, dan fingerprint, lalu meminta konfirmasi kepercayaan
  eksplisit sebelum store aktif. Store dilarang ditambah diam-diam
  oleh ekstensi, collection, workspace, file project, atau tautan.
- Store kustom wajib ditandai **belum terverifikasi** secara default,
  walau tanda tangannya valid secara kriptografis. Label
  terverifikasi/resmi hanya boleh untuk store resmi berkunci terpaku,
  publisher terverifikasi di store resmi, atau fingerprint yang user
  cocokkan sendiri di luar aplikasi.
- Menghapus store wajib menghentikan update dari store itu dan
  dilarang menghapus ekstensi terpasang. Asal store tiap ekstensi
  wajib tetap tercatat dan ditampilkan di halaman detail.

### 21.2 Katalog schema v1 dan sekat per aplikasi

- Index akar menyatakan schema-version, store, waktu terbit dan
  kedaluwarsa, serta shard katalog per aplikasi beserta SHA-256
  shard. `index.json` kanonis; `index.toml` cermin yang wajib
  identik isinya bila diterbitkan.
- Aplikasi hanya boleh mengunduh shard aplikasinya sendiri dan arsip
  ekstensi yang dipilih user. Mengunduh repo registry atau ekstensi
  lain dilarang.
- Tiap ekstensi wajib memuat id, nama, kategori, `target-apps`,
  publisher dan status verified/official, lisensi, README, preview,
  dan `versions[]` multi-versi. Tiap versi wajib memuat SemVer,
  channel (`stable`/`beta`), status yanked + alasan bila yanked,
  changelog, `api-version`, standar dan versi standar per aplikasi
  tujuan, `min-app-versions`, izin, serta download berisi URL,
  SHA-256, ukuran, dan tanda tangan Ed25519 (`key-id`, nilai, payload
  yang ditandatangani mencakup store-id, extension-id, version,
  sha256, dan target-apps).
- Ekstensi multi-aplikasi wajib muncul di shard tiap aplikasi
  tujuannya dengan id, versi, dan checksum yang sama persis, dan
  menyatakan standar tiap aplikasi. Aplikasi dilarang menampilkan
  atau memasang ekstensi yang tidak menyatakan dirinya di
  `target-apps`.
- `latest-stable` adalah versi stable tertinggi yang tidak yanked;
  versi beta dan yanked dilarang menjadi default install.

### 21.3 Pilih versi dan Install v1

- Halaman detail wajib menyediakan pemilih versi dengan default
  `latest-stable` yang kompatibel. Versi beta dan versi lama hanya
  dipilih eksplisit oleh user.
- Versi tidak kompatibel (`api-version`, standar, atau
  `min-app-versions` tidak terpenuhi) wajib ditampilkan nonaktif
  dengan alasan jelas, dilarang disembunyikan diam-diam. Versi yanked
  dilarang dipasang baru; ekstensi yanked yang sudah terpasang tidak
  dihapus paksa dan user diarahkan update/rollback.
- Sebelum install, aplikasi wajib menampilkan versi terpilih,
  changelog, **kapabilitas** (`kind` + `capabilities`) dan selisih
  kapabilitasnya, izin dan selisih izin terhadap versi terpasang,
  kompatibilitas, ukuran, checksum, status tanda tangan, publisher,
  dan store asal. Persetujuan user terikat pada set kapabilitas +
  izin yang ditampilkan itu: manifest paket yang menyatakan
  kapabilitas atau izin di luar yang ditampilkan ditolak saat
  install (fail-closed), dan manifest di disk yang berubah melebihi
  grant membuat ekstensi corrupt/tidak aktif sampai user menyetujui
  ulang. Katalog yang tidak menyatakan `capabilities` (entri lama)
  berarti hanya `kind` utama yang disetujui: ekstensi satu-kind yang
  sah tetap terpasang, paket multi-kapabilitas ditolak dengan pesan
  yang menyebut kewajiban registry menyatakan `capabilities` per
  versi, dan tidak ada jalur yang memperlebar persetujuan itu
  diam-diam — termasuk auto-install ekstensi default dan update
  otomatis. Install versi bukan terbaru wajib diberitahukan
  berarti ekstensi terpin ke versi itu.
- Urutan Install v1 wajib: unduh ke folder sementara → periksa
  ukuran dan SHA-256 → verifikasi tanda tangan Ed25519 terhadap
  kunci store/publisher yang dinyatakan → cocokkan manifest di dalam
  paket dengan katalog (id, versi, izin, `target-apps`, standar) →
  persetujuan kapabilitas + izin user → ekstrak ke staging → pindah atomik ke
  folder ekstensi. Gagal di langkah mana pun wajib membuang file
  sementara, dilarang memasang sebagian, dan versi lama wajib tidak
  tersentuh.

### 21.4 Pin, update, rollback

- User boleh memin ekstensi ke versi persis. Ekstensi terpin dilarang
  di-update otomatis sampai pin dilepas; update manual tetap boleh
  dengan konfirmasi eksplisit.
- Update otomatis hanya boleh bila store dan publisher sama, izin
  **dan kapabilitas** tidak bertambah, channel sama, ekstensi tidak
  terpin, dan checksum serta tanda tangan lulus. Di luar syarat itu
  update wajib manual dengan selisih kapabilitas + izin ditampilkan;
  kapabilitas/izin yang berubah wajib persetujuan ulang sebelum
  aktif (§5, §15.1).
- Versi sebelumnya wajib disimpan sampai versi baru terbukti jalan.
  User wajib bisa rollback ke versi sebelumnya dari halaman detail
  tanpa jaringan; sesudah rollback ekstensi terpin ke versi hasil
  rollback. Downgrade lewat pemilih versi diperlakukan sama dan wajib
  memperingatkan data key-value ekstensi mungkin tidak kompatibel
  mundur.

### 21.5 Uninstall

- Uninstall menghapus arsip, aset, cache, dan data key-value
  ekstensi itu saja; data collection/workspace user dilarang ikut
  terhapus. Konfirmasi wajib menyebut nama ekstensi dan data
  ekstensi yang hilang.
- Bila tema/ikon/komponen ekstensi sedang aktif, aplikasi wajib
  kembali ke bawaan sebelum menghapus. Ekstensi bawaan aplikasi
  dilarang dihapus, hanya boleh dinonaktifkan (§16.2).
- Schema v1 tidak mengenal dependensi antar-ekstensi; uninstall
  dilarang berjenjang menghapus ekstensi lain. Menghapus store bukan
  uninstall (§21.1).

### 21.6 Verified, checksum, signature

- Checksum, tanda tangan, dan label terverifikasi adalah tiga hal
  berbeda dan wajib ditampilkan terpisah: SHA-256 membuktikan file
  sama dengan katalog; tanda tangan Ed25519 membuktikan pemegang
  kunci yang dinyatakan; label terverifikasi/resmi adalah keputusan
  kepercayaan (§21.1). Tanda tangan valid dilarang ditampilkan
  seolah berarti terverifikasi.
- Rotasi kunci dinyatakan di index dengan `key-id` baru. Kunci yang
  dicabut wajib masuk daftar pencabutan index dan paket bertanda
  tangan kunci itu wajib ditolak.
- Index yang melewati waktu kedaluwarsanya wajib ditandai katalog
  basi, dilarang diam-diam dianggap segar.

### 21.7 Offline dan mode aman

- **Offline**: ekstensi terpasang wajib tetap jalan tanpa jaringan;
  katalog terakhir yang terunduh tetap bisa dilihat dengan penanda
  waktu unduh dan status basi; install offline hanya dari paket yang
  sudah ter-cache atau file manual; kegagalan cek update wajib
  ditampilkan sebagai status, dilarang menghalangi pemakaian.
- **Mode aman**: aplikasi wajib menyediakan satu perintah
  menonaktifkan semua ekstensi sekaligus — pihak ketiga, store
  kustom, dan bawaan/default — termasuk pilihan saat aplikasi dibuka
  untuk pemulihan crash. Selama mode aman tidak ada ekstensi yang
  enabled dan tidak ada unduhan/registrasi ekstensi default aktif;
  banner mode aman selalu terlihat selama aktif, dan keluar mode
  aman wajib mengembalikan keadaan aktif/nonaktif sebelumnya persis
  (§20).
