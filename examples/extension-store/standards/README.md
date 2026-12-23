# Standar per Aplikasi

Standar ekstensi dibuat per aplikasi di atas satu inti bersama, karena
tiap aplikasi beda kebutuhan. Manifest dan katalog menyatakan standar
dan versi standar yang dipakai tiap versi ekstensi (`standards[]`), dan
CI registry/store memvalidasi terhadap standar itu.

| Berkas | Standar | Aplikasi | Status |
| --- | --- | --- | --- |
| `core.md` | inti bersama | semua | Ringkasan; normatif di `docs/EXTENSION-STANDARD.md` §15–§21 |
| `nyawit-api.md` | `nyawit-api` 0.1 | `nyawit-api` | Resmi; normatif di `docs/EXTENSION-STANDARD.md` |
| `editor.md` | `nyawit-editor` 0.1 | `editor` | **Draf contoh**, belum standar resmi editor |
| `launcher.md` | `nyawit-launcher` 0.1 | `launcher` | **Draf contoh**, belum standar resmi launcher |

Perubahan standar yang mematahkan ekstensi terbit wajib versi standar
(dan bila perlu versi API) baru; versi lama didukung minimal dua rilis
aplikasi. Ekstensi lama tidak boleh rusak diam-diam saat standar
berubah.
