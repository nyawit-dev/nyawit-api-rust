# Distribusi, pembaruan, dan rollback

Dokumen ini menjelaskan paket rilis Nyawit API sebagai produk: file apa
saja yang diterbitkan, bagaimana pembaruan bekerja di tiap jalur
instalasi, dan bagaimana kembali ke versi sebelumnya (rollback) bila
versi baru bermasalah. Lisensi paket-paket ini ada di
[LISENSI.md](LISENSI.md).

## Paket rilis

Setiap rilis di GitHub menerbitkan, per platform:

| Platform | File | Jalur pembaruan |
| --- | --- | --- |
| Linux x86_64 / arm64 | `nyawit_<versi>_<amd64\|arm64>.deb` | package manager (apt/dpkg) |
| Linux x86_64 / arm64 | `nyawit-linux-<arch>.tar.gz` | updater di dalam aplikasi |
| Windows x86_64 / arm64 | `nyawit-<arch>-setup.exe` (NSIS, per-user) | updater di dalam aplikasi |
| Windows x86_64 / arm64 | `nyawit-windows-<arch>.zip` | updater di dalam aplikasi |
| macOS universal | `Nyawit-macos-universal.dmg` | updater di dalam aplikasi |
| macOS universal | `Nyawit-macos-universal.tar.gz` | updater di dalam aplikasi |
| Semua platform | `nyawit-cli-<arch>-<os>` (arsip CLI) | unduh ulang |
| Semua platform | `SHA256SUMS` | — |

Semua paket memuat teks lisensi (`LICENSE`, `LICENSE-MIT`,
`LICENSE-GPL-3.0-or-later`). Paket .deb menaruhnya di
`/usr/share/doc/nyawit/` beserta file `copyright`; installer Windows
menampilkan ringkasan lisensi sebelum instalasi dan memasang ketiga
file di samping `nyawit.exe`; bundle macOS menaruhnya di
`Contents/Resources/` dan .dmg juga menyertakannya di samping aplikasi.

### .deb (Linux, package manager)

- Dibangun dari binary `--no-default-features`: updater di dalam
  aplikasi tidak ikut ter-compile, karena `/usr/bin/nyawit` dimiliki
  package manager dan hanya package manager yang boleh mengubahnya.
  Settings → About pada build ini menyatakan pembaruan dikelola package
  manager, bukan menampilkan kartu updater yang tidak berfungsi.
- `Depends` menyatakan library runtime yang dibutuhkan binary
  (xkbcommon, X11/xcb, dbus, libc), `Recommends` untuk Vulkan/GL.
- Desktop entry dan ikon hicolor terpasang di tempat standar; cache
  desktop/ikon di-refresh sesudah instalasi dan penghapusan bila
  utilitasnya ada.

### Installer Windows (NSIS)

- Per-user, tanpa prompt admin, ke
  `%LOCALAPPDATA%\Programs\Nyawit API`, dengan shortcut Start Menu dan
  entri Add/Remove Programs lengkap (ikon, lokasi, tautan, NoModify /
  NoRepair).
- Halaman lisensi ditampilkan sebelum instalasi; file lisensi terpasang
  di samping binary. Uninstall menghapus binary, file lisensi, salinan
  rollback updater (`nyawit-previous.exe`), dan file sementara updater.
- Tutup Nyawit API sebelum memasang versi baru di atas instalasi lama;
  Windows tidak mengizinkan menimpa executable yang sedang berjalan.

### .dmg (macOS)

- Berisi `Nyawit.app` universal (Apple Silicon + Intel), tautan
  Applications, dan file lisensi. Bundle dibangun oleh
  `packaging/macos/build-app.sh`: `Info.plist` memuat identifier
  `io.github.nyawit-dev.nyawit`, versi numerik `CFBundleVersion`
  (suffix seperti `-nyawit.1` hanya di versi tampilan), kategori
  developer-tools, dan catatan copyright gabungan GPL/MIT.
- Build ini belum ditandatangani/notarisasi Apple (code signing
  ditunda); Gatekeeper dapat meminta konfirmasi pertama kali membuka.

## Pembaruan di dalam aplikasi

Build default (tar, zip, setup.exe, .dmg) memuat updater:
Settings → About → Updates memeriksa rilis GitHub terbaru. Jaminannya:

- hanya rilis yang lebih baru dari versi berjalan yang ditawarkan dan
  dipasang; versi sama atau lebih lama ditolak sebelum unduhan apa pun;
- unduhan hanya dari host GitHub lewat HTTPS, dibatasi ukurannya, dan
  diverifikasi terhadap `SHA256SUMS` rilis bila ada; ketidakcocokan
  checksum menolak instalasi;
- binary hasil ekstrak diverifikasi headernya (ELF/Mach-O/PE) sebelum
  menggantikan binary berjalan;
- pemeriksaan saat aplikasi dibuka bersifat opt-in (Settings → About →
  Check on launch); mati berarti tanpa jaringan saat mulai.

### Fallback bila updater gagal

Updater tidak pernah menjadi satu-satunya jalan:

- Pemeriksaan yang gagal (jaringan, rilis tidak terjangkau) tidak
  mengganggu aplikasi: kegagalannya dicatat dan ditampilkan di
  Settings → About, binary yang berjalan tidak disentuh.
- Unduhan yang checksum-nya tidak cocok, header binary-nya tidak
  dikenal, atau salinan rollback-nya tidak bisa ditulis membatalkan
  instalasi sebelum binary diganti — versi yang berjalan tetap utuh.
- Fallback manual selalu tersedia: unduh paket versi yang diinginkan
  dari halaman rilis GitHub dan pasang menimpa instalasi sekarang
  (arsip tar/zip, `setup.exe`, `.dmg`, atau `.deb`). Paket-paket itu
  produk yang sama dengan yang dipasang updater.
- Build .deb tidak punya updater sama sekali; fallback-nya adalah
  package manager itu sendiri (`apt install` versi yang diinginkan).

## Rollback

### Jalur updater (tar/zip/setup.exe/.dmg)

Sebelum binary diganti, updater menyalin binary yang sedang berjalan ke
`nyawit-previous` (Windows: `nyawit-previous.exe`) di direktori yang
sama. Satu generasi saja: pembaruan berikutnya mengganti salinan itu
dengan versi yang ia ganti. Bila salinan tidak bisa ditulis, pembaruan
dibatalkan — pembaruan yang berhasil selalu menyisakan jalan kembali.

Kembali ke versi sebelumnya dari aplikasi: Settings → About →
Rollback → **Rollback sekarang**, lalu jalankan ulang. Tombol itu
menukar kedua file yang sama; bila belum ada `nyawit-previous` (belum
pernah memperbarui lewat updater), barisnya menjelaskan hal itu dan
tombolnya nonaktif. Bila aplikasi versi baru tidak bisa dibuka sama
sekali, tukar filenya manual:

1. Tutup Nyawit API.
2. Di direktori binary, tukar kedua file: ubah nama `nyawit` menjadi
   `nyawit-baru`, ubah nama `nyawit-previous` menjadi `nyawit`, lalu
   ubah nama `nyawit-baru` menjadi `nyawit-previous`. (Di Windows nama
   filenya `nyawit.exe` dan `nyawit-previous.exe`.)
3. Jalankan `nyawit` seperti biasa; versi sebelumnya yang berjalan.
   Menukar sekali lagi mengembalikan versi yang lebih baru.

Di macOS binary ada di dalam bundle
(`Nyawit.app/Contents/MacOS/nyawit`, salinannya
`Nyawit.app/Contents/MacOS/nyawit-previous`); prosedur tukarnya sama.
Alternatif yang lebih sederhana di semua platform: unduh arsip versi
sebelumnya dari halaman rilis dan pasang menimpa instalasi sekarang.

Catatan: rollback menukar binary saja. Data lokal aplikasi (sesi,
history, secret environment) dan file project tidak diubah; format
project YAML tidak berubah antar versi dalam satu seri rilis, tetapi
versi yang jauh lebih lama mungkin tidak membaca field yang lebih baru
— field tak dikenal diabaikan, bukan merusak file.

### Jalur package manager (.deb)

Rollback adalah memasang ulang paket versi sebelumnya:

```sh
sudo apt install ./nyawit_<versi-sebelumnya>_amd64.deb
# atau, bila versi itu masih ada di repositori apt Anda:
sudo apt install nyawit=<versi-sebelumnya>
```

Build .deb tidak punya updater dan tidak menyimpan `nyawit-previous`;
package manager adalah satu-satunya yang mengubah `/usr/bin/nyawit`,
termasuk saat rollback.

## Batas yang diakui

- Code signing Windows/macOS, notarization, SBOM, dan fuzzing belum
  dikerjakan (ditunda atas keputusan pemilik proyek).
- `Depends` .deb dideklarasikan manual mengikuti library build rilis,
  belum dihitung otomatis dengan `dpkg-shlibdeps`.
- Installer NSIS dan .dmg hanya bisa dibangun penuh di runner
  Windows/macOS; di Linux yang terverifikasi adalah skrip bundle
  macOS, struktur .deb, dan konsistensi workflow rilis.
- Rollback updater menyimpan satu generasi; melompat dua versi ke
  belakang memakai arsip rilis lama.
- Rilis lama yang tidak menerbitkan `SHA256SUMS` dipasang updater
  tanpa verifikasi checksum (hanya verifikasi header binary); semua
  rilis sekarang menerbitkannya dan ketidakcocokan menolak instalasi.
