# Example Auth

Contoh dokumentasi ekstensi untuk halaman detail Extensions. Ekstensi
sungguhannya ada di
`crates/nyawit-extensions/examples/extensions/example-auth/`; entri
katalog dan paket di contoh store ini placeholder.

![Preview placeholder Example Auth](assets/preview.svg)

- **Fungsi**: menambah header `X-Nyawit-Signature` dari method dan URL
  request ter-redaksi, plus `X-Nyawit-Key-Id` dari variabel non-secret
  `key_id` bila tersedia.
- **Kategori / aplikasi tujuan**: `auth` / `nyawit-api`, standar
  `nyawit-api` 0.1.
- **Izin**: `auth.sign` (menghitung header auth) dan
  `variables.read` (variabel non-secret saja). Secret tidak pernah
  masuk memori ekstensi; request yang dilihat guest sudah ter-redaksi.
- **Contoh pakai**: pasang, setujui kedua izin, pilih skema auth ini di
  tab Auth, kirim request — header tanda tangan muncul di request
  terkirim.
- **Versi**: 0.2.0 stabil terbaru; 0.3.0-beta.1 hanya channel beta;
  memilih 0.1.0 berarti terpin ke 0.1.0. Izin sama di semua versi,
  jadi update tidak minta persetujuan ulang.
- **Batasan**: contoh tanda tangan sederhana, bukan skema perusahaan
  sungguhan; hanya request dari tab request pada permukaan yang
  dinyatakan standar.
- **Lisensi**: MIT. **Laporan bug**: repo pembuat dari halaman detail
  (versi ekstensi, versi aplikasi, dan standar terisi otomatis, tanpa
  data pribadi/secret).
