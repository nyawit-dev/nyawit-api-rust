# Panduan script nyawit-engine

Script di Nyawit API bisa ditulis dengan bahasa kecil buatan Nyawit Dev
sendiri, **nyawit-engine** — bukan JavaScript, dan tidak perlu belajar
JavaScript untuk memakainya. Bahasa ini memang dibuat sempit: cukup untuk
mengambil token dari respons, memeriksa status, dan menyimpan variabel
untuk request berikutnya. Referensi lengkapnya ada di
[README crate nyawit-engine](../crates/nyawit-engine/README.md); halaman
ini ringkasannya untuk pemakaian sehari-hari.

## Gambaran cepat

```nyawit
// Script test sesudah respons login diterima.
assert(response.status == 200, "login harus 200");
let data = json_parse(response.body);
assert(data.token != null, "respons login harus punya token");
set_var("token", data.token);
test("dapat token", data.token != null);
```

- `response.status` adalah kode status HTTP, `response.body` isi respons
  sebagai teks.
- `json_parse(...)` mengubah teks JSON menjadi nilai yang bisa diakses
  dengan titik: `data.token`, `data.user.id`, `data.items[0]`. Field yang
  tidak ada menghasilkan `null`, bukan error.
- `assert(kondisi, pesan)` menghentikan script dengan pesan itu bila
  kondisi salah. `test(nama, kondisi)` mencatat hasil bernama di tab
  Tests tanpa menghentikan script.
- `set_var(nama, nilai)` menyimpan variabel untuk request berikutnya;
  baca lagi dengan `get_var(nama)` atau pakai sebagai `{{nama}}` di URL,
  header, dan body. Yang belum pernah disimpan membaca `null`.
- `print(nilai)` / `log(nilai)` menulis satu baris ke tab Console,
  untuk memeriksa isi variabel.

## Yang bisa ditulis

```nyawit
let harga = 15000;
let jumlah = 3;
let total = harga * jumlah;              // + - * / % semua ada

if total > 40000 {
    print("mahal: " + str(total));
} else {
    print("murah");
}

for item in ["nasi", "kopi"] {
    print(item);
}

fn diskon(harga, persen) {
    return harga - harga * persen / 100;
}
print(diskon(total, 10));
```

Nilai yang dikenal: `null`, `true`/`false`, angka, string `"..."`,
list `[1, 2, 3]`, dan map `{ nama: "sari" }`. Komentar diawali `//`.
Yang dianggap salah dalam `if`/`while` hanya `null`, `false`, `0`, dan
string kosong; untuk kejelasan tetap tulis pemeriksaan eksplisit seperti
`if token != null { ... }`.

Builtin bahasa antara lain: `assert`,
`assert_eq`/`assert_ne`/`assert_contains`, `len`, `type_of`,
`str`/`num`/`bool`, `json_parse`, `json_stringify`, `json_get`,
`contains`, `keys`/`values`, `push`/`pop`, `range`, `upper`, `lower`,
`trim`, `replace`, `split`, `join`, `slice`, `starts_with`/`ends_with`,
`abs`/`floor`/`ceil`/`round`/`min`/`max`, `now_ms`, `date_format`,
`regex_match`/`regex_replace`/`regex_find_all`, `base64_encode`/
`base64_decode`, `sha256_hex`, `hmac_sha256_hex`, `url_encode`/
`url_decode`, `uuid`/`random_id`. Fungsi permukaan aplikasi —
`test`, `log`/`print`, `get_var`/`set_var`, `get_env`/`set_env`
(environment, permukaan tersendiri), `get_header`/`set_header`,
`send_request`, dan kawan-kawannya — disediakan lapisan integrasi
aplikasi, bukan builtin engine, jadi efeknya selalu sampai ke
aplikasi. Daftar persisnya di README crate dan `docs/SCRIPTING.md`.

## Contoh alur: register → login → booking

1. **Register** — simpan id pengguna:

   ```nyawit
   assert(response.status == 201, "register harus 201");
   let data = json_parse(response.body);
   set_var("user_id", data.id);
   ```

2. **Login** — simpan token:

   ```nyawit
   assert(response.status == 200, "login harus 200");
   let data = json_parse(response.body);
   assert(data.token != null, "respons login harus punya token");
   set_var("token", data.token);
   ```

3. **Booking** — header `Authorization: Bearer {{token}}`, lalu periksa:

   ```nyawit
   assert(response.status == 201, "booking harus 201");
   let data = json_parse(response.body);
   assert_eq(data.status, "confirmed");
   set_var("booking_id", data.id);
   ```

## Keamanan dan batas

Script berjalan di sandbox: tidak bisa membaca file, menjalankan
perintah sistem, atau membaca environment komputer. Satu-satunya
jalan keluar adalah permukaan aplikasi di atas — termasuk
`send_request`, yang pada jalur MCP tunduk pada penjaga host yang
sama dengan pengiriman request utama.
Script juga dibatasi jumlah langkah, waktu, perkiraan memori, kedalaman
fungsi, dan ukuran string/list/map, jadi loop yang tidak berhenti akan
dihentikan dengan pesan error — aplikasi tidak ikut macet. Error
menyebut baris dan kolom tempat masalahnya.

Tetap baca script dari collection orang lain sebelum menjalankannya:
script bisa menyimpan variabel dan mengubah alur request Anda, sama
seperti di klien API lain. Jangan `print` token atau kata sandi — log
tampil di Console dan bisa ikut laporan.

## Pindah dari script lama

- `set_env(...)` menulis environment dan `set_var(...)` variabel
  runtime — dua permukaan tersendiri, pilih yang dimaksud.
- `env("x")` dulu memberi `""` bila belum diatur; sekarang
  `get_env("x")`/`get_var("x")` memberi `null`: ganti pemeriksaan
  `!= ""` menjadi `!= null`.
- `response.json()` → `json_parse(response.body)`;
  `response.text()` → `response.body`.
- Nama variabel yang salah ketik sekarang error (dulu diam-diam `null`),
  lengkap dengan baris dan kolomnya. `json_parse` pada teks bukan JSON
  juga sekarang error, bukan `null`.
- `sha256` → `sha256_hex`, `hmac_sha256` → `hmac_sha256_hex`, dan
  urutan argumen regex dibalik: `regex_match(teks, pola)`.
- Sekarang ada loop (`while`, `for ... in`), fungsi sendiri (`fn`),
  literal list/map, indeks `data.items[0]`, dan operator `* / %`.

Script JavaScript gaya Bruno/Postman (`bru.*`, `req.*`, `res.*`,
`pm.*`) tidak dijalankan lagi: aplikasi menolaknya dengan pesan
migrasi yang menyebut padanannya di permukaan baru.

## Lisensi

nyawit-engine adalah kontribusi Nyawit Dev berlisensi GPL-3.0-or-later;
lihat [LICENSE](../crates/nyawit-engine/LICENSE) di crate engine —
berkas itu memuat teks lengkap GPL-3.0.
