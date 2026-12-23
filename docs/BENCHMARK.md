# Benchmark collection besar (10.000 dan 50.000 request)

Dokumen ini mencatat baseline membuka collection besar, supaya regresi
performa dan memori terlihat pada perubahan berikutnya. Ini baseline,
bukan performance budget — budget formal ditunda atas keputusan pemilik
proyek.

## Cara menjalankan

```sh
cargo run --release -p nyawit-store --example bench_collection
# atau ukuran tertentu:
cargo run --release -p nyawit-store --example bench_collection -- 10000 50000
```

Benchmark menghasilkan collection OpenCollection YAML sintetis di
direktori sementara (100 request GET per folder, satu environment),
lalu mengukur tiga jalur baca yang dipakai aplikasi:

- `read_shallow` — buka lazy: manifest, environment, stub request root,
  dan stub folder tingkat pertama. Inilah biaya membuka collection di
  sidebar; isi folder dibaca per tingkat saat dibuka.
- `index_metadata` — indeks pencarian: metadata ringan (nama, method,
  URL) semua request tanpa parse penuh.
- `read` — baca penuh: seluruh pohon request ter-parse, seperti
  import/export dan runner.

Setiap tahap melaporkan waktu dinding dan RSS proses
(`/proc/self/status`, Linux) sebelum dan sesudah tahap, jadi baseline
memori proses dan biaya tiap tahap terpisah. Waktu generate file tidak
dihitung. Jumlah request hasil tiap tahap diverifikasi sama dengan
yang digenerate; benchmark gagal keras bila tidak.

## Hasil acuan

Diukur 2026-12-23 di VM pengembangan bersama (x86_64, 4 vCPU terlihat,
CPU dibagi banyak pekerja plan lain — angka waktu karena itu lebih
lambat dari mesin kosong; pakai untuk perbandingan relatif antar tahap
dan antar ukuran, bukan sebagai janji kecepatan). Build `--release`.

RSS baseline proses sebelum tahap apa pun: 2,4 MiB. VM saat pengukuran
sangat terbebani (build release benchmark sendiri memakan 37 menit
karena CPU dibagi banyak pekerja plan), jadi angka waktu di bawah
jauh lebih lambat dari mesin kosong — yang bermakna adalah perbandingan
antar tahap dan antar ukuran, serta RSS-nya.

| Request | Tahap | Waktu | RSS sebelum → sesudah |
| ---: | --- | ---: | --- |
| 10.000 | `read_shallow` (buka lazy, 100 folder stub) | 79 ms | 2,4 → 3,2 MiB |
| 10.000 | `index_metadata` (indeks cari, 10.000 entri) | 2,13 dtk | 3,2 → 6,5 MiB |
| 10.000 | `read` (baca penuh, 10.000 request) | 5,18 dtk | 5,3 → 54,8 MiB |
| 50.000 | `read_shallow` (buka lazy, 500 folder stub) | 493 ms | 54,8 → 54,8 MiB |
| 50.000 | `index_metadata` (indeks cari, 50.000 entri) | 12,69 dtk | 54,8 → 61,2 MiB |
| 50.000 | `read` (baca penuh, 50.000 request) | 43,10 dtk | 61,2 → 262,3 MiB |

RSS sesudah semua hasil dilepas tetap di puncak tahap terakhir
(54,8 MiB sesudah 10.000, 262,3 MiB sesudah 50.000): allocator proses
menahan halaman yang pernah dipakai, jadi baseline ukuran berikutnya
mulai dari puncak sebelumnya. Jumlah request tiap tahap terverifikasi
sama dengan yang digenerate (10.000 dan 50.000); benchmark akan gagal
keras bila tidak.

## Membaca angka

- Buka lazy (`read_shallow`) tidak membaca isi folder, jadi biayanya
  hampir tidak tumbuh dari 10.000 ke 50.000 request — yang tumbuh
  hanya jumlah stub folder tingkat pertama.
- Indeks pencarian membaca metadata ringan tiap file; biayanya linear
  terhadap jumlah request dan jauh di bawah baca penuh.
- Baca penuh mem-parse semua YAML; inilah jalur termahal waktu dan
  memori, dan hanya dipakai saat memang seluruh pohon dibutuhkan.
- RSS sesudah tahap dilepas menunjukkan memori yang dikembalikan
  allocator ke proses (belum tentu ke sistem operasi).

## Batas

- Collection sintetis seragam (request GET kecil, tanpa body/script/
  example). Collection nyata dengan body besar, script, dan example
  akan lebih mahal pada baca penuh; buka lazy dan indeks tidak
  terpengaruh isi body.
- Satu kali jalan per ukuran, tanpa pemanasan cache file sistem yang
  terkontrol; ulangi beberapa kali untuk angka yang stabil.
- RSS hanya terbaca di Linux; di platform lain benchmark tetap
  melaporkan waktu.
