# Keamanan Nyawit API

Dokumen ini merangkum batas keamanan yang ditegakkan kode. Versi
Inggrisnya: [`SECURITY.md`](SECURITY.md). Standar ekstensi lengkap ada
di [`EXTENSION-STANDARD.md`](EXTENSION-STANDARD.md).

## Ekstensi WASM

1. Guest berjalan di Wasmtime tanpa WASI: tidak ada akses file,
   socket, atau proses kecuali lewat host function yang diizinkan
   permission-nya.
2. Setiap invokasi guest dibatasi fuel (instruksi), memori linear,
   jumlah instance/memori/tabel dan elemen tabel, anggaran host-call
   (jumlah panggilan per jenis, total panggilan, total byte), dan
   deadline wall-clock (dicek di host function dan ditegakkan epoch
   interruption untuk guest yang tidak memanggil host sama sekali).
3. HTTP keluar hanya lewat host: HTTPS saja, host harus ada di
   allowlist yang disetujui pengguna, IP privat/loopback/link-local/
   CGNAT dan bentuk mapped-nya ditolak, header framing/hop-by-hop
   dibuang, ukuran header/body permintaan dan respons dibatasi.
   Redirect diikuti manual maksimal 5 hop dan **setiap hop
   divalidasi ulang** terhadap allowlist; header kredensial dibuang
   bila hop menyeberang host.
4. Ekstensi default yang terpasang dan aktif tanpa dialog persetujuan
   dipin di binary: id → kind + permission maksimum. Default yang
   berubah kind, tumbuh kapabilitas, atau meminta permission di luar
   pin ditolak di semua jalur otomatis dan hanya bisa dipasang manual
   lewat dialog persetujuan.
5. Paket ekstensi dibuka di staging dengan batas entri/ukuran file/
   total; path traversal, symlink/hardlink, nama reserved Windows
   (`CON`, `NUL`, `COM1`, …), alternate data stream (`file:stream`),
   titik/spasi di ujung nama, dan tabrakan case-insensitive ditolak.
6. Katalog store yang sudah kedaluwarsa (`expires-at-unix` lewat)
   ditolak untuk instalasi/update/repair/rollback. Keadaan revocation
   kunci dan yank versi hanya bergerak maju: katalog lama yang
   di-replay tidak bisa menghidupkan lagi kunci yang dicabut atau
   versi yang di-yank.
7. UiTree deklaratif dari plugin dibatasi jumlah node, kedalaman,
   anak per node, total edge, dan ukuran teks; anak bersama (DAG) dan
   siklus ditolak sehingga renderer berjalan linear, dan action id di
   namespace host (`nyawit:`, `system:`, `host:`) ditolak agar panel
   plugin tidak meniru dialog sistem.

## Updater

1. Rilis tanpa aset `SHA256SUMS` tidak pernah ditawarkan atau
   dipasang; verifikasi checksum wajib, bukan best-effort.
2. Unduhan hanya HTTPS dari host GitHub yang dikenal, redirect
   dibatasi ke host yang sama; klien API bertoken hanya berbicara ke
   `api.github.com`.
3. Ekstraksi arsip membatasi ukuran hasil dekompresi dan jumlah
   entri; berkas temp di samping executable memakai nama acak dan
   dibuat eksklusif (`create_new`), tidak mengikuti symlink yang
   ditanam sebelumnya.

## Rilis dan CI

1. Action GitHub dipin dengan SHA commit penuh.
2. Sinkronisasi upstream membuka pull request; otomasi tidak pernah
   push langsung ke `master`.
3. Body rilis wajib per-versi (`docs/releases/v<versi>.md`); build
   `workflow_dispatch` selalu prerelease dan tetap draft, tidak
   pernah menjadi "latest" untuk updater.
4. `THIRD_PARTY_NOTICES.md` dan lisensi font tertanam
   (`FONT-LICENSES`) ikut di setiap paket.
5. CI menjalankan `cargo-audit` (RustSec) sebagai bagian gerbang.

## Yang sengaja ditunda (keputusan Tuan)

- Signature ekstensi wajib: katalog resmi saat ini diverifikasi
  checksum SHA-256 dan signature Ed25519 bila ada; mewajibkannya
  menunggu keputusan Tuan. Pin kind/permission default di atas adalah
  mitigasi yang berlaku selama penundaan itu.
- SBOM, fuzzing, dan code-signing biner: ditunda, dicatat di sini
  agar tidak dianggap sudah ada.
- Optimasi memori: ditunda; batas di atas adalah batas keamanan,
  bukan penekanan memori.
