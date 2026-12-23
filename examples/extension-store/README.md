# Contoh Registry / Store Ekstensi Nyawit

Folder ini adalah **contoh format** registry/store ekstensi (schema v1):
katalog multi-versi, sekat per aplikasi, standar per aplikasi, dan
dokumentasi Markdown dengan preview. Ini **bukan store live**:

- Paket di `packages/` hanya file teks placeholder supaya checksum
  SHA-256 dan ukuran di katalog bisa diverifikasi. Paket itu **tidak
  bisa dipasang** sebagai ekstensi.
- Tanda tangan dan kunci di katalog adalah placeholder dan **tidak
  valid**. Store contoh ini berstatus `unverified-example` dan tidak
  boleh dipercaya untuk instalasi sungguhan.
- URL `example.invalid` memang tidak menunjuk ke mana-mana.

Aturan normatifnya ada di
[`docs/EXTENSION-STANDARD.md`](../../docs/EXTENSION-STANDARD.md) §21 dan
rencana di [`docs/EXTENSIONS-WASM-PLAN.md`](../../docs/EXTENSIONS-WASM-PLAN.md)
§10. Bila contoh ini dan standar berbeda, standar yang berlaku.

![Preview placeholder panel Extensions](assets/preview-store.svg)

![Preview placeholder halaman detail ekstensi](assets/preview-detail.svg)

## Isi folder

```text
store.toml                     # deskriptor store: yang ditambah user lewat Add Store
index.json                     # katalog kanonis schema v1 (semua aplikasi, multi-versi)
index.toml                     # cermin TOML katalog yang sama, wajib identik isinya
apps/nyawit-api/index.json     # shard katalog sekat Nyawit API (+ README.md)
apps/editor/index.json         # shard katalog sekat editor (+ README.md)
apps/launcher/index.json       # shard katalog sekat launcher (+ README.md)
standards/                     # standar inti bersama + standar per aplikasi
extensions/<id>/README.md      # contoh dokumentasi ekstensi + assets/preview.svg
packages/*.nyawit-ext          # paket placeholder (teks, bukan paket pasang)
assets/*.svg                   # preview placeholder SVG lokal
validate.py                    # pemeriksa konsistensi contoh (python3, tanpa cargo)
```

Aplikasi hanya mengunduh **shard aplikasinya sendiri**
(`apps/<app>/index.json`, checksum-nya dinyatakan di index akar) dan
arsip ekstensi yang dipilih user. Repo registry dan ekstensi lain tidak
ikut tertarik.

## Sekat per aplikasi dan standar per aplikasi

| Aplikasi (`target-apps`) | Shard | Standar | Status standar |
| --- | --- | --- | --- |
| `nyawit-api` | `apps/nyawit-api/` | `nyawit-api` 0.1 | Resmi: `docs/EXTENSION-STANDARD.md` |
| `editor` | `apps/editor/` | `nyawit-editor` 0.1 | Draf contoh di `standards/editor.md` |
| `launcher` | `apps/launcher/` | `nyawit-launcher` 0.1 | Draf contoh di `standards/launcher.md` |

- Ekstensi menyatakan aplikasi tujuan di manifest dan katalog
  (`target-apps`). Aplikasi hanya menampilkan/memasang ekstensi yang
  menyatakan dirinya.
- Ekstensi multi-aplikasi (contoh: `nyawit.hutan-icons`) menyatakan
  semua aplikasi tujuannya secara eksplisit, muncul di tiap shard-nya
  dengan id, versi, dan checksum yang sama persis, dan menyatakan
  standar tiap aplikasi di daftar `standards` per versi.
- Standar dibuat per aplikasi di atas satu standar inti bersama
  (`standards/core.md`): manifest, izin, sandbox, secret tidak keluar,
  checksum/tanda tangan, siklus hidup, dan dokumentasi sama untuk semua;
  kategori, hook, dan izin khas beda per aplikasi.

## Katalog multi-versi (schema v1)

Tiap ekstensi di `index.json`/`index.toml` memuat: `id`, `name`,
`kind`, `target-apps`, `description`, `publisher` (termasuk
`verified`/`official`), `license`, `repository`, `readme`, `preview`,
`installs` (agregat, tanpa data pribadi), `latest-stable`, dan
`versions[]` terurut versi terbaru dulu. Tiap versi memuat:

- `version` (SemVer), `channel` (`stable`/`beta`), `yanked` +
  `yanked-reason`, `released-at`, `changelog`;
- `api-version`, `standards[]` per aplikasi, `min-app-versions` per
  aplikasi, `permissions[]`;
- `download`: `url`, `sha256`, `size`, dan `signature`
  (Ed25519, `key-id`, nilai tanda tangan, payload yang ditandatangani:
  store-id + extension-id + version + sha256 + target-apps).

Contoh yang sengaja ditunjukkan katalog ini: versi beta
(`nyawit.example-auth 0.3.0-beta.1`, tidak jadi default), versi di-yank
(`contoh.faker-indonesia 1.0.0`, tidak bisa dipasang baru), publisher
belum terverifikasi (`contoh.*`), dan ekstensi multi-aplikasi
(`nyawit.hutan-icons`).

## Add Store

Store resmi adalah bawaan aplikasi. User boleh menambah store lain
(**Add Store**) dari URL HTTPS atau file/folder lokal yang menunjuk
deskriptor seperti `store.toml` (id, nama, publisher, `index-url`,
aplikasi yang dilayani, kunci publik + fingerprint). Alurnya:

1. User menempel URL/file store. Aplikasi mengambil deskriptor dan
   index, lalu menampilkan nama store, publisher, aplikasi yang
   dilayani, dan fingerprint kunci.
2. User mengonfirmasi kepercayaan secara eksplisit. Store tidak pernah
   ditambah diam-diam oleh ekstensi, collection, workspace, atau tautan.
3. Store kustom **belum terverifikasi secara default**, walau tanda
   tangannya valid secara kriptografis (kunci bikinan sendiri).
   Label terverifikasi hanya untuk store resmi berkunci terpaku
   (pinned) di aplikasi, atau fingerprint yang user cocokkan sendiri
   di luar aplikasi.
4. Menghapus store menghentikan update dari store itu, tetapi **tidak**
   menghapus ekstensi yang sudah terpasang; asal store tiap ekstensi
   tetap tercatat di halaman detailnya.

## Pilih versi dan Install v1

Halaman detail menampilkan pemilih versi. Default-nya `latest-stable`
yang kompatibel; versi beta dan versi lama bisa dipilih eksplisit.
Sebelum Install, halaman detail wajib menampilkan: versi terpilih,
changelog, izin (dan selisih izin terhadap versi terpasang),
kompatibilitas `api-version`/`standards`/`min-app-versions`, ukuran,
checksum, status tanda tangan, publisher, dan store asal.

- Versi yang tidak kompatibel tetap ditampilkan, dinonaktifkan dengan
  alasan jelas — tidak disembunyikan diam-diam.
- Versi yanked tidak bisa dipasang baru. Yang sudah terpasang tidak
  dihapus paksa; user diarahkan update/rollback.
- Install versi bukan terbaru berarti ekstensi **terpin** ke versi itu
  (diberitahukan sebelum konfirmasi), supaya tidak langsung di-update
  otomatis kembali ke terbaru.
- Instalasi v1: unduh ke folder sementara → periksa ukuran dan
  SHA-256 → verifikasi tanda tangan Ed25519 → cocokkan manifest di
  dalam paket dengan katalog (id, versi, izin, target-apps, standar)
  → minta persetujuan izin → ekstrak ke staging → pindah atomik.
  Gagal di langkah mana pun: file sementara dibuang, tidak ada
  instalasi sebagian, versi lama tidak tersentuh.

## Pin, update, rollback

- **Pin**: user memin ekstensi ke versi persis. Ekstensi terpin tidak
  di-update otomatis sampai pin dilepas; update manual tetap bisa
  dengan konfirmasi.
- **Update otomatis** hanya bila: store dan publisher sama, izin tidak
  bertambah, channel sama, tidak terpin, dan checksum + tanda tangan
  lulus. Di luar itu update manual dengan selisih izin ditampilkan dan
  persetujuan ulang bila izin berubah.
- **Rollback**: versi sebelumnya disimpan di disk sampai versi baru
  terbukti jalan, jadi rollback dari halaman detail tidak butuh
  jaringan. Sesudah rollback ekstensi terpin ke versi hasil rollback.
  Downgrade lewat pemilih versi diperlakukan sama, dengan peringatan
  data key-value ekstensi mungkin tidak kompatibel mundur.

## Uninstall

Uninstall menghapus arsip, aset, cache, dan data key-value ekstensi
itu saja; data collection/workspace user tidak ikut terhapus.
Konfirmasi menyebut nama ekstensi dan data yang hilang. Bila
tema/ikon/komponen ekstensi sedang aktif, aplikasi kembali ke bawaan
dulu sebelum menghapus. Ekstensi bawaan aplikasi tidak bisa dihapus,
hanya dinonaktifkan. Schema v1 tidak punya dependensi antar-ekstensi,
jadi uninstall tidak berjenjang ke ekstensi lain. Menghapus store
bukan uninstall (lihat Add Store).

## Verified, checksum, signature

Tiga hal berbeda, tidak boleh dicampur di UI:

1. **Checksum SHA-256** membuktikan file yang terunduh sama dengan
   yang dinyatakan katalog.
2. **Tanda tangan Ed25519** membuktikan katalog/paket ditandatangani
   pemegang kunci store/publisher yang dinyatakan.
3. **Label terverifikasi/resmi** adalah keputusan kepercayaan:
   hanya store resmi berkunci terpaku dan publisher terverifikasi di
   store resmi yang boleh memakainya. Tanda tangan valid dari store
   kustom tidak otomatis berarti terverifikasi.

Rotasi kunci dinyatakan di index (`key-id` baru); kunci yang dicabut
masuk daftar pencabutan index dan paket bertanda tangan kunci itu
ditolak. Index yang kedaluwarsa (`expires-at`) ditampilkan sebagai
katalog basi, bukan diam-diam dianggap segar.

## Offline dan mode aman

- **Offline**: ekstensi terpasang tetap jalan; katalog terakhir yang
  terunduh tetap bisa dilihat dengan penanda waktu unduh dan status
  basi; install hanya dari paket yang sudah ter-cache atau file
  manual; cek update yang gagal ditampilkan sebagai status, bukan
  error yang menghalangi.
- **Mode aman (safe mode)**: satu perintah menonaktifkan semua
  ekstensi pihak ketiga dan dari store kustom sekaligus; ekstensi
  bawaan tetap jalan. Banner mode aman selalu terlihat selama aktif.
  Keluar mode aman mengembalikan keadaan aktif/nonaktif sebelumnya
  persis. Mode aman juga bisa dipilih saat aplikasi dibuka, untuk
  memulihkan aplikasi yang crash karena ekstensi.

## Memeriksa contoh ini

```sh
python3 validate.py
```

Pemeriksa memastikan: `index.json` identik `index.toml`, shard tiap
aplikasi cocok dengan katalog akar dan checksum shard benar, checksum
dan ukuran paket placeholder benar, sekat per aplikasi dan standar per
versi konsisten, `latest-stable` benar, serta README/preview yang
dirujuk ada dan SVG-nya valid. Tanda tangan placeholder dilaporkan
sebagai peringatan, bukan kelulusan.
