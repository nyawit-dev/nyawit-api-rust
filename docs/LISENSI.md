# Lisensi Nyawit API

Nyawit API adalah fork dari [Rustman](https://github.com/rust-man-org/rustman)
oleh Animesh Chaudhri. Lisensinya gabungan dua bagian, dan keduanya
dipertahankan apa adanya:

| Bagian | Lisensi | Teks lengkap |
| --- | --- | --- |
| Warisan upstream Rustman | MIT | [`LICENSE-MIT`](../LICENSE-MIT) |
| Kontribusi Nyawit Dev (kode baru dan perubahan untuk Nyawit API) | GPL-3.0-or-later | [`LICENSE-GPL-3.0-or-later`](../LICENSE-GPL-3.0-or-later) |
| [nyawit-editor-components](https://github.com/nyawit-dev/nyawit-editor-components), library editor dan komponen yang di-link aplikasi | GPL-3.0-or-later | di repositori library tersebut |

Ringkasan gabungannya ada di [`LICENSE`](../LICENSE) di akar repositori,
dengan identifier SPDX `GPL-3.0-or-later AND MIT`. Metadata Cargo
(`license` di `Cargo.toml` akar dan workspace) memakai identifier yang
sama.

## Artinya untuk distribusi

Karena kontribusi Nyawit Dev dan library editornya GPL-3.0-or-later,
mendistribusikan Nyawit API sebagai satu kesatuan — termasuk biner
gabungan hasil rilis (.deb, installer Windows, .dmg, arsip tar/zip, dan
`nyawit-cli`) — mengikuti kewajiban GPL-3.0-or-later:

- penerima berhak atas kode sumber yang sesuai (*corresponding source*),
  yang tersedia di repositori ini;
- penerima boleh menyalin, mengubah, dan mendistribusikan kembali di
  bawah syarat GPL tersebut, termasuk kewajiban meneruskan lisensi yang
  sama pada karya turunannya;
- catatan hak cipta dan teks MIT upstream di `LICENSE-MIT` tetap berlaku
  untuk bagian warisan Rustman dan wajib dipertahankan.

Teks ketiga file lisensi ikut di dalam setiap paket rilis: di
`/usr/share/doc/nyawit/` pada .deb, di samping `nyawit.exe` pada
installer Windows dan zip, di `Contents/Resources/` pada bundle macOS
dan di samping aplikasi pada .dmg, serta di dalam arsip tar Linux/macOS.

## Kontribusi

Kontribusi yang masuk ke repositori ini diterima di bawah
GPL-3.0-or-later, sama seperti kontribusi Nyawit Dev lainnya. Bagian
yang berasal dari upstream Rustman tidak berubah lisensinya menjadi GPL;
ia tetap MIT, dan catatan upstream-nya tidak dihapus.

Dokumen ini ringkasan untuk pembaca, bukan nasihat hukum. Bila ada
perbedaan, teks di `LICENSE-MIT` dan `LICENSE-GPL-3.0-or-later` yang
berlaku.

## Provenans dan SPDX

Identifier SPDX gabungan proyek adalah `GPL-3.0-or-later AND MIT`
(metadata Cargo dan header `SPDX-License-Identifier` pada berkas yang
disentuh pengerasan keamanan). Bagian MIT adalah warisan Rustman oleh
Animesh Chaudhri; kontribusi Nyawit Dev adalah GPL-3.0-or-later.
Notice pihak ketiga (ikon Lucide/Feather, font tertanam) ada di
[`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md) dan ikut di setiap
paket rilis bersama `FONT-LICENSES`. Audit provenans per-baris penuh
(header SPDX di seluruh berkas) belum dilakukan; jangan mengklaimnya
sudah mekanis sampai header itu lengkap.
