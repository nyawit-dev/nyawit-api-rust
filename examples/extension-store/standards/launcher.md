# Standar `nyawit-launcher` 0.1 — DRAF CONTOH

Aplikasi tujuan: `launcher`. Ini draf contoh untuk menunjukkan bentuk
standar per aplikasi di katalog; **belum standar resmi launcher** dan
belum mengikat pembuat ekstensi launcher mana pun. Di atas standar inti
bersama (`core.md`), draf ini mengusulkan:

- Kategori: `theme` (gaya launcher), `icons` (ikon aplikasi/folder),
  `widget` (pohon komponen deklaratif digambar launcher),
  `component` (varian komponen mengikuti kontrak komponen launcher,
  pola `ThemeStyleComponent` yang sudah ada di launcher-tv).
- Izin khas draf: `ui.widget`, `ui.component`, `apps.read` (daftar
  aplikasi terpasang, nama + ikon saja), `network` (daftar host).
  Ekstensi dilarang meluncurkan aplikasi/proses sendiri; membuka
  aplikasi hanya lewat aksi launcher atas ketukan user.
- Widget wajib ringan: dimuat lazy, batas fuel/memori per render,
  tidak polling tanpa izin yang dinyatakan.
- Contoh di katalog: `nyawit.launcher-jam-hutan` (widget jam
  multi-versi), `nyawit.hutan-icons` (ikon multi-aplikasi).
