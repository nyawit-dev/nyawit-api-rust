# gRPC di Nyawit API

Nyawit API punya klien gRPC native: skema tidak dikompilasi dari file
`.proto`, melainkan diambil dari *server reflection* server tujuan.
Method yang dipilih dipanggil secara dinamis — body request ditulis
sebagai JSON, di-encode menjadi pesan protobuf sesuai skema hasil
reflection, dan responsnya ditampilkan kembali sebagai JSON.

## Memulai

- Buat tab gRPC dari menu "+" pada strip tab, menu New di sidebar,
  command palette, atau ketik URL `grpc://host:port` — panel beralih
  mode. Menu protokol pada URL bar juga bisa mengubah tab antara HTTP,
  WebSocket, SSE, dan gRPC.
- Isi endpoint (`host:port`, atau `http://`/`https://` lengkap), lalu
  jalankan discovery: aplikasi meminta daftar service dan method lewat
  Server Reflection dan menampilkannya untuk dipilih.
- Pilih method, tulis body JSON di editor (editor yang sama dengan body
  HTTP, bertema aplikasi), isi metadata bila perlu, lalu Call. Body
  kosong dikirim sebagai objek kosong `{}`.
- Metadata adalah pasangan nama/nilai teks ASCII yang menjadi header
  metadata gRPC, misalnya `authorization: Bearer <token>` — gunakan
  `{{variabel}}` environment untuk nilai rahasia seperti biasa.

## Cara kerja

1. Aplikasi membuka channel ke endpoint (TLS dengan root tepercaya
   sistem operasi untuk `https://` atau pilihan TLS).
2. Discovery memakai Server Reflection API `v1`: daftar service,
   lalu descriptor tiap service, dibangun menjadi pool skema.
3. Panggilan unary meng-encode JSON terhadap tipe pesan input method,
   mengirimnya, dan men-decode balasan terhadap tipe pesan output.
   Tidak ada code generation; pesan adalah `DynamicMessage` dari
   skema hasil reflection.

## Batas yang diakui

- **Hanya unary.** Method streaming (client, server, atau dua arah)
  tampil di daftar discovery berlabel `(streaming)`, tetapi
  memanggilnya ditolak dengan penjelasan. Dukungan streaming belum ada
  pada basis ini.
- **Reflection `v1` saja.** Server yang hanya mengekspos reflection
  nama lama `v1alpha` belum terjangkau.
- **Skema hanya dari server.** Memuat file `.proto` atau descriptor
  set manual untuk server tanpa reflection belum didukung; aktifkan
  reflection di server untuk memakai fitur ini.
- **Metadata teks ASCII saja.** Metadata biner berakhiran `-bin` belum
  didukung.
- **Field default tidak ditampilkan.** JSON respons menghilangkan
  field yang server biarkan pada nilai default protobuf-nya.
- **TLS standar.** Verifikasi terhadap root tepercaya sistem operasi;
  belum ada pinning sertifikat atau CA kustom per request.

## Pemecahan masalah

- Discovery gagal dengan pesan reflection: pastikan server mengaktifkan
  Server Reflection `v1` (di banyak framework ini layanan terpisah yang
  harus didaftarkan eksplisit) dan endpoint/port benar.
- Method terlihat tetapi Call ditolak sebagai streaming: itu batas
  unary di atas, bukan kesalahan konfigurasi.
- JSON ditolak saat encode: nama field harus mengikuti skema protobuf
  (nama field proto, bukan alias), dan nilai enum ditulis sebagai nama
  enum-nya.
