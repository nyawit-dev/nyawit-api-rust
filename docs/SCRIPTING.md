# Scripting di Nyawit API

Script pre-request dan test adalah JavaScript penuh dengan permukaan
API Bruno (`bru.*`, `req.*`, `res.*`), dijalankan QuickJS — engine yang
sama dengan sandbox Bruno. Tab **Assert** yang deklaratif mencakup
pemeriksaan tanpa kode. **Global scripts** (Settings → General) berjalan
sebelum script tiap request, supaya setup bersama tidak disalin ke
setiap request. Referensi bahasa lama (nyawit-engine) ada di
[scripting.html](scripting.html); script lama tetap berjalan.

## Kapan script berjalan

1. Global pre-request script, lalu pre-request script request:
   sebelum request dikirim. Di sinilah `req.*` mengubah request dan
   `bru.setVar` menyiapkan variabel.
2. Request dikirim.
3. Test script: sesudah respons diterima. `res.*` membaca respons,
   `test(nama, fn)` dan `expect(...)` mencatat hasil ke tab **Tests**,
   `console.log(...)` ke tab **Console**.

Di `nyawit-cli run` urutan yang sama berlaku, dan variabel yang diatur
satu request dibaca request berikutnya; `--no-scripts` mematikannya.

## Permukaan API

- `bru.getVar(nama)` / `bru.setVar(nama, nilai)` — variabel runtime
  yang hidup selama sesi/run; terbaca sebagai `{{nama}}`.
- `bru.getEnvVar(nama)` / `bru.setEnvVar(nama, nilai)` — variabel
  environment aktif.
- `bru.sendRequest(...)` — mengirim request HTTP dari script, misalnya
  untuk mengambil token sebelum request utama.
- `bru.sleep(ms)` — jeda.
- `req.setUrl`, `req.setMethod`, `req.setHeader`, `req.deleteHeader`,
  `req.setBody` — mengubah request yang akan dikirim (pre-request).
- `res.getStatus()`, `res.getStatusText()`, `res.getBody()`,
  `res.getHeader(nama)`, `res.getHeaders()`, `res.getResponseTime()`,
  `res.getUrl()` — membaca respons (test). Properti `res.status`,
  `res.body`, dan kawan-kawannya juga tersedia.
- `test(nama, fn)` dan `expect(nilai)` gaya chai — assertion yang
  hasilnya tampil per nama di tab Tests; kegagalan assertion membuat
  request dihitung gagal, termasuk di CLI (exit status 1).

## Contoh

Pre-request: ambil token dan simpan sebagai variabel.

```js
const res = await bru.sendRequest({
  method: "POST",
  url: "{{base_url}}/auth/login",
  headers: { "Content-Type": "application/json" },
  data: { username: bru.getEnvVar("username"), password: bru.getEnvVar("password") },
});
bru.setVar("token", res.data.token);
```

Test: periksa status dan isi respons.

```js
test("status 200", () => {
  expect(res.getStatus()).to.equal(200);
});
test("punya id", () => {
  expect(res.getBody()).to.have.property("id");
});
```

## Batas dan keamanan

- Script berjalan di sandbox QuickJS dengan batas memori 256 MiB;
  script yang gagal (exception, timeout) dilaporkan sebagai kegagalan
  script, bukan menjatuhkan aplikasi.
- Script adalah kode dari collection Anda: membuka collection dari
  orang lain berarti script-nya berjalan saat request dikirim. Baca
  script collection asing sebelum mengirim request-nya, sama seperti
  di Bruno/Postman.
- Nilai secret environment tidak ditulis ke file project oleh script;
  `bru.setEnvVar` mengubah nilai runtime/environment lokal. Jangan
  `console.log` secret — log tampil di Console dan dapat ikut laporan.
- Bahasa script lama (nyawit-engine, `set_env(...)`,
  `test(nama, kondisi)`) tetap dijalankan untuk script lama: script
  bermarker JavaScript/Bruno diperlakukan JavaScript, yang tanpa marker
  dicoba sebagai bahasa lama lebih dulu. Script baru tulis JavaScript.
