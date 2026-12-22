# Protokol: gRPC, SSE/WebSocket, OAuth2, dan retry

Catatan perilaku tahap protokol. Mock server tetap ditunda dan tidak
dibangun di tahap ini.

## gRPC

- Empat pola panggilan: unary, server-streaming, client-streaming, dan
  bidirectional. Metode streaming ditandai di picker; Call menjalankannya
  live dan pesan respons menempel satu per baris di panel Response
  (dibatasi ±1 MiB teks, sisanya dihitung di status).
- Isi editor Request JSON untuk streaming: satu objek, array JSON
  (satu pesan per elemen), atau satu objek per baris (NDJSON).
  Server-streaming memakai pesan pertama; client/bidirectional tetap
  terbuka — tombol **Send** mengirim isi editor lagi, **Half-close**
  menutup sisi request, **Cancel** membatalkan panggilan sungguhan.
- Skema: default server reflection `v1`, otomatis jatuh ke `v1alpha`
  bila server lama tidak melayani `v1`. Field **Local schema** menerima
  path `.proto` (beberapa file dipisah `;`, import dicari di folder
  file itu) atau satu file descriptor set
  (`protoc --descriptor_set_out`). Dengan skema lokal, Discover tidak
  butuh koneksi dan server tanpa reflection tetap bisa dipanggil.
- Metadata dari baris header tab. Kunci berakhiran `-bin` nilainya
  base64 (standar/URL-safe, dengan/tanpa padding) dan dikirim sebagai
  metadata biner; kunci duplikat ditambahkan, bukan ditimpa.
- TLS `grpcs://` memverifikasi ke root sistem plus CA kustom dan
  identitas klien (mTLS) dari Settings jaringan yang sama dengan HTTP.
- Batas jujur: belum ada certificate pinning per-request (tonic tidak
  menyediakan pinned leaf di konfigurasi TLS-nya), JSON respons
  menghilangkan field bernilai default, dan path skema lokal bersifat
  runtime per tab (tidak tersimpan di file collection).

## SSE dan WebSocket

- Keduanya reconnect otomatis dengan backoff terukur (500 ms berlipat
  dua sampai 30 s, jitter, maks 10 percobaan; anggaran segar lagi
  sesudah koneksi sempat membawa data). Status tab menunjukkan
  percobaan dan alasannya; Disconnect manual menghentikan reconnect.
- SSE: reconnect membawa `Last-Event-ID`, menghormati hint `retry:`
  server, timeout dial 10 s, dan stream yang diam total 90 s dianggap
  mati lalu didial ulang. Penolakan 4xx (selain 408/429) final.
- WebSocket: timeout dial 10 s, ping tiap 30 s, diam 90 s dianggap
  mati. Pesan yang dikirim saat reconnect mengantre di antrean
  terbatas (64) dan terkirim sesudah tersambung lagi.
- Backpressure: semua antrean terbatas. Konsumen lambat menahan
  pembacaan soket (SSE/gRPC) atau membuat pengirim menunggu (WS/gRPC),
  bukan menumpuk tanpa batas.

## OAuth2

- Refresh token ditukar otomatis saat access token kosong/kedaluwarsa,
  dengan retry terbatas hanya untuk kegagalan transien (429/5xx,
  koneksi gagal). `invalid_grant` tidak di-retry: refresh token yang
  mati dibersihkan dari tab dan status meminta sign-in ulang.
- Rotasi refresh token dari provider selalu disimpan; provider yang
  tidak mengirim rotasi mempertahankan token lama.
- Tombol **Revoke tokens** (RFC 7009) mencabut refresh token lalu
  access token, lalu membersihkan keduanya dari tab. URL revocation
  bisa diisi manual; kosong berarti diturunkan dari Access Token URL
  (`/token` → `/revoke`), dan bila tidak bisa diturunkan pengguna
  diminta mengisinya — token tidak dikirim ke alamat tebakan.
- Batas jujur: URL revocation runtime per tab (format Bruno tidak
  punya field-nya).

## Retry policy HTTP dan collection runner

- Kebijakan terukur di `nyawit-core::retry`: maks 3 percobaan, backoff
  200 ms berlipat dua sampai 5 s dengan jitter, `Retry-After`
  (detik maupun HTTP-date) dihormati sampai 30 s, dan semuanya di
  dalam satu deadline timeout request.
- Hanya metode idempoten (GET/HEAD/PUT/DELETE/OPTIONS) yang dikirim
  ulang, hanya untuk status transien 408/429/502/503/504 dan kegagalan
  koneksi/baca body. POST/PATCH dan 500 tidak di-retry, supaya tidak
  menggandakan request yang mungkin sudah mendarat.
- Jumlah percobaan tercatat di respons (`attempts`), tampil di tabel
  dan laporan runner (JSON/HTML) bila lebih dari satu.
