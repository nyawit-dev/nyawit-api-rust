# Scripting di Nyawit API

Script pre-request dan test ditulis dalam bahasa **nyawit-engine** —
bahasa script buatan Nyawit Dev sendiri, dijalankan interpreter Rust
dengan sandbox ketat dan batas sumber daya yang jelas. Permukaan
API-nya permukaan standar Nyawit (di bawah), bukan API Bruno
(`bru.*`/`req.*`/`res.*`) atau Postman (`pm.*`): JavaScript Bruno dan
Postman **tidak didukung, atas keputusan pemilik Nyawit API**. Script
lama yang masih memakai permukaan itu, atau bahasa nyawit-engine lama,
ditolak dengan pesan migrasi yang menyebut penggantinya, bukan gagal
tanpa penjelasan. Tab **Assert** yang deklaratif mencakup pemeriksaan
tanpa kode. **Global scripts** (Settings → General) berjalan sebelum
script tiap request, supaya setup bersama tidak disalin ke setiap
request. Referensi bahasanya ada di crate `crates/nyawit-engine`
(README-nya); halaman ini permukaan API script-nya.

## Kapan script berjalan

1. Global pre-request script, lalu pre-request script request:
   sebelum request dikirim. Di sinilah `set_header`/`set_body` dan
   kawan-kawannya mengubah request dan `set_var` menyiapkan variabel.
2. Request dikirim.
3. Test script: sesudah respons diterima. Map `response` membaca
   respons, `test(nama, kondisi)` mencatat hasil ke tab **Tests**,
   `log(...)` ke tab **Console**.

Di `nyawit-cli run` urutan yang sama berlaku, dan variabel yang diatur
satu request dibaca request berikutnya; `--no-scripts` mematikannya.

## Permukaan API

Dua map global, potret keadaan saat script mulai:

- `request` — `url`, `method`, `name`, `body`, `headers` (nama header
  huruf kecil), `cookies`.
- `response` — `status`, `status_text`, `body` (juga
  `response_body`), `headers`, `response_time_ms`; `null` di
  pre-request script. `body` berupa teks; pakai `json_parse(...)`
  untuk membacanya sebagai nilai.

Fungsi host:

- `get_env(nama)` / `set_env(nama, nilai)` / `delete_env(nama)` —
  variabel environment aktif; yang tidak ada membaca `null`.
- `get_var(nama)` / `set_var(nama, nilai)` / `delete_var(nama)` —
  variabel runtime yang hidup selama sesi/run, terbaca sebagai
  `{{nama}}`, dan nilainya menjaga tipenya (angka tetap angka).
- `get_collection_var(nama)` / `set_collection_var(nama, nilai)` /
  `delete_collection_var(nama)` — variabel collection.
- `get_header(nama)` — header request (pre-request) atau header
  respons (test), tidak peka huruf besar/kecil.
- `set_header(nama, nilai)` / `delete_header(nama)`, `set_body(nilai)`,
  `set_url(url)`, `set_method(method)` — mengubah request yang akan
  dikirim (pre-request). Nilai map/list ditulis sebagai JSON-nya.
- `get_cookie(nama)` — cookie request.
- `test(nama, kondisi)` dan `test(nama, kondisi, pesan)` — mencatat
  hasil bernama ke tab Tests tanpa menghentikan script; test yang
  gagal membuat request dihitung gagal, termasuk di CLI (exit
  status 1).
- `log(...)` — menulis satu baris ke tab Console.
- `send_request({url, method, headers, body, params, timeout_ms})`
  (atau `send_request(url)`) — mengirim request HTTP dari script,
  misalnya untuk mengambil token sebelum request utama; menjawab map
  `{status, status_text, headers, body, data}` dengan `data` isi body
  yang ter-parse JSON (atau `null`). Pengiriman yang ditolak/gagal
  adalah error script dengan alasannya.
- `set_next_request(nama)` / `set_next_request(null)` /
  `skip_request()` — mengarahkan runner: lompat ke request bernama,
  akhiri iterasi, atau lewati request ini.
- `sleep(ms)` — jeda, paling lama 60 detik dan dijepit ke sisa batas
  waktu script.

Di luar itu bahasa nyawit-engine menyediakan builtin-nya sendiri
(`json_parse`, `json_stringify`, `len`, `contains`, `assert`, dan
seterusnya; lihat README crate engine). Script tidak punya akses ke
file, proses, atau environment sistem operasi; satu-satunya jalan
keluar adalah permukaan di atas.

Nama builtin, nama fungsi host di atas, dan global
`request`/`response` terpesan: tidak dapat dideklarasikan ulang,
dibayangi, atau ditugaskan; deklarasi ulang nama yang sama di scope
yang sama juga ditolak. Member/indeks pada `null` (mis.
`response.status` di pre-request) membaca `null`, seperti kunci map
yang tidak ada. `set_var`/`set_env` menolak nilai `null` dan angka
non-finite — menghapus nilai memakai `delete_var`/`delete_env`.
Efek yang sudah diminta script sebelum ia gagal (hasil `test`, baris
`log`, `set_var`) tetap tercatat; hanya penerapan perubahan
header/body/url/method ke request yang akan dikirim yang menunggu
fase pre-request berhasil utuh.

Assertion deklaratif tab **Assert** tetap dievaluasi (di Rust, tanpa
JavaScript) dengan 28 operator yang sama: `eq`, `neq`, `gt`, `gte`,
`lt`, `lte`, `in`, `notIn`, `contains`, `notContains`, `length`,
`matches`, `notMatches`, `startsWith`, `endsWith`, `between`,
`isEmpty`, `isNotEmpty`, `isNull`, `isUndefined`, `isDefined`,
`isTruthy`, `isFalsy`, `isJson`, `isNumber`, `isString`, `isBoolean`,
`isArray`. Ekspresinya jalur seperti `res.status` atau `res.body.id`
(`response.`/`request.` juga diterima, begitu pula nama variabel
telanjang), dan nilai pembandingnya boleh memuat `{{variabel}}`.
`isTruthy`/`isFalsy` mengikuti kebenaran bahasa (hanya
undefined/`null`/`false`/`0`/string kosong yang falsy), field yang
tidak ada gagal untuk `matches`/`contains`/`startsWith` dan
negasinya, dan daftar `in` menghormati koma di dalam kutip.

## Contoh

Pre-request: ambil token dan simpan sebagai variabel.

```nyawit
let login = send_request({
  url: get_env("base_url") + "/auth/login",
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body: { username: get_env("username"), password: get_env("password") }
});
set_var("token", login.data.token);
```

Test: periksa status dan isi respons.

```nyawit
let data = json_parse(response.body);
test("status 200", response.status == 200);
test("punya id", data.id != null);
log("respons dalam", response.response_time_ms, "ms");
```

## Batas dan keamanan

- Script berjalan di sandbox nyawit-engine dengan batas langkah,
  waktu dinding, dan memori; script yang gagal atau melewati batas
  dilaporkan sebagai kegagalan script, bukan menjatuhkan aplikasi.
- Script adalah kode dari collection Anda: membuka collection dari
  orang lain berarti script-nya berjalan saat request dikirim. Baca
  script collection asing sebelum mengirim request-nya.
- `send_request` tunduk pada penjaga host yang sama dengan pengiriman
  request utama di jalur MCP: URI final (sesudah `params`
  di-percent-encode) yang dinilai penjaga, URL yang tidak disetujui
  manusia ditolak sebelum berangkat, dan redirect tidak diikuti di
  bawah penjaga. Header `Host`, `Content-Length`, dan
  `Transfer-Encoding` tidak dapat diatur dari script, dan body
  kirim/terima dibatasi batas string script (1.000.000 byte).
- Nilai secret environment tidak ditulis ke file project oleh script;
  `set_env` mengubah nilai runtime/environment lokal. Jangan
  `log` secret — log tampil di Console dan dapat ikut laporan.
- Script JavaScript Bruno/Postman dan script bahasa lama tidak
  dijalankan lagi: yang terdeteksi memakai `bru.`, `pm.`,
  `console.log`, `const`, `=>`, dan pola sejenisnya ditolak dengan
  pesan migrasi yang menunjuk permukaan di atas. Tulis ulang script
  itu dalam bahasa nyawit-engine.
