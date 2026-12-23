# Standar Inti Bersama (ringkasan contoh)

Berlaku untuk semua aplikasi Nyawit. Dokumen normatifnya
`docs/EXTENSION-STANDARD.md` §15–§21; ringkasan ini tidak menggantikannya.

- Ekstensi berkode adalah WASM di sandbox; ekstensi data (tema, ikon,
  snippet) tanpa kode. Bukan native library, bukan proses bebas.
- Manifest menyatakan `id` (`publisher.nama`), `version` SemVer,
  `api-version`, `kind`, `target-apps`, standar + versi standar per
  aplikasi, `license` SPDX + file `LICENSE`, dan semua `permissions`
  yang dipakai — tidak lebih.
- Izin ditampilkan dan disetujui user sebelum install selesai; izin
  baru pada update wajib persetujuan ulang. Izin tidak naik diam-diam.
- Secret tidak pernah masuk memori ekstensi dalam bentuk apa pun;
  secret hanya dirujuk `{{variabel}}` dan diisi aplikasi.
- Tidak ada akses file/jaringan/proses bebas; hanya host API sesuai
  izin dan daftar host yang user setujui.
- Paket diverifikasi ukuran + SHA-256 + tanda tangan Ed25519, dan
  manifest di dalam paket dicocokkan dengan katalog, sebelum ekstrak.
  Gagal verifikasi berarti ditolak utuh.
- Dokumentasi `README.md` wajib: fungsi, kategori, aplikasi tujuan,
  izin dan alasannya, contoh pakai, batasan, lisensi, laporan bug.
  Gambar dokumentasi aset paket/registry terverifikasi; aplikasi tidak
  memuat gambar/pelacak luar saat menampilkan dokumentasi.
- Siklus hidup sama di semua aplikasi: Add Store, pilih versi,
  install, aktif/nonaktif, pin, update, rollback, uninstall, offline,
  mode aman — lihat `../README.md` dan standar §21.
- Statistik katalog hanya agregat jumlah pasang; tidak ada data
  pribadi, isi collection, atau telemetri tanpa izin eksplisit.
