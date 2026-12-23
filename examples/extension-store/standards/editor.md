# Standar `nyawit-editor` 0.1 — DRAF CONTOH

Aplikasi tujuan: `editor`. Ini draf contoh untuk menunjukkan bentuk
standar per aplikasi di katalog; **belum standar resmi editor** dan
belum mengikat pembuat ekstensi editor mana pun. Di atas standar inti
bersama (`core.md`), draf ini mengusulkan:

- Kategori: `theme` (token UI + sintaks), `icons`, `snippets`,
  `language` (definisi bahasa: highlight, folding, indent),
  `formatter`, `linter`, `ui` (panel/status bar deklaratif),
  `component` (gaya/varian komponen editor).
- Izin khas draf: `documents.read` (dokumen yang user izinkan),
  `documents.write`, `network` (daftar host), `ui.panel`,
  `ui.component`. Secret dan file bebas tetap dilarang inti bersama.
- Preview tema/ikon digambar dari data ekstensi itu sendiri (token
  warna, bentuk SVG), bukan hanya screenshot.
- Contoh di katalog: `nyawit.editor-hutan-theme` (tema data
  multi-versi), `contoh.editor-snippet-minang` (snippet pihak ketiga
  belum terverifikasi), `nyawit.hutan-icons` (ikon multi-aplikasi).
