# Audit kasus ekstensi ala Zed — celah jujur

Dokumen ini memetakan kasus-kasus yang dihadapi sistem ekstensi Zed
(WIT berversi `since_v0.0.1` … `since_v0.8.0`, host memilih linker per
versi manifest, sandbox WASM, dev extension, lisensi wajib) ke keadaan
sistem ekstensi Nyawit API di branch `feature-experimental`.
**Penerapan ini belum sempurna.** Kolom "Keadaan" adalah fakta kode
saat audit ditulis, bukan klaim paritas dengan Zed.

## Tabel kasus

| Kasus | Keadaan di Nyawit | Bukti / tes |
|---|---|---|
| Install gagal / sebagian (download putus, arsip rusak) | Unpack ke folder staging `.{id}.tmp`; target lama baru diganti setelah manifest valid, dengan backup yang dipulihkan bila rename gagal. Record terpasang sebelum download selesai, jadi kegagalan download meninggalkan record tanpa payload — notice panel kini menampilkan kegagalan itu, tetapi record-nya tidak otomatis di-rollback. | Tes `install_package_bytes` (arsip korup, checksum salah, id tidak cocok meninggalkan instalasi lama utuh) |
| Update | Plan prepare → approve → apply; izin baru diminta ulang; versi lama disimpan sebagai target rollback; pin ikut pindah pada update manual yang disetujui. Payload baru diunduh sesudah record berubah (lihat celah di atas). | Tes UI ekstensi (install/update/rollback/pin) |
| Uninstall saat aktif | Record + grant dicabut, tema/ikon aktif kembali ke bawaan, auth berhenti menandatangani (tombstone mencegah default bangkit lagi), folder payload di disk dihapus. | Tes handler uninstall |
| Enable / disable | Switch persisten per record; satu tema dan satu paket ikon aktif (yang lain dimatikan di registry agar switch tidak berbohong); snippet/auth membaca flag yang sama; paket yang gagal dimuat membatalkan switch-nya. | Tes switch persisten + sync auth fail-closed |
| Versi API/WIT tidak cocok | Host baru `0.1.0` (`wit/since_v0.1.0`). Manifest/catalog dengan `api-version` di luar `0.1.x` ditolak jujur (`UnsupportedApiVersion` / tidak installable), tidak crash. Belum ada pemilihan linker per versi seperti Zed — baru satu versi kontrak, jadi ekstensi API lebih baru memang belum bisa jalan. | Tes manifest + katalog `installable()` |
| Sandbox crash / fuel habis | Wasmtime tanpa WASI; guest hanya boleh import `env.get_variable`; fuel + cap memori + cap ukuran modul/payload; guest gagal → pengiriman dibatalkan (fail-closed), tidak terkirim tanpa tanda tangan. Belum ada isolasi proses: crash native di host Wasmtime tetap bisa menjatuhkan aplikasi. | Tes host (import asing ditolak, fuel) |
| Registry tidak terjangkau / offline | Fetch katalog gagal → status `Failed` + notice; ekstensi terpasang tetap jalan dari disk; default yang sudah di disk dipulihkan tanpa download. Belum ada cache katalog persisten, jadi Marketplace kosong saat offline meski kemarin pernah termuat. | Tes katalog gagal di handler (notice) |
| Checksum / signature gagal | SHA-256 diverifikasi sebelum unpack; salah → ditolak, instalasi lama utuh. Tanda tangan Ed25519 ada di katalog dan ditampilkan di dialog persetujuan, **tetapi belum diverifikasi saat download** (kunci publik resmi belum ditanam di aplikasi) — checksum dari katalog yang sama bukan pengganti tanda tangan. | Tes checksum salah |
| Path traversal / symlink saat unpack | Sandbox WASM tidak mencakup ekstraksi arsip (kasus Zed). Unpack menolak path absolut/`..`, entri symlink/hardlink/device, dan membatasi jumlah entri + ukuran per file + total unpack; download dibatasi ukurannya. | Tes traversal, symlink, ukuran |
| Konflik id / versi / tema | Id paket harus sama dengan id katalog; id tidak valid ditolak sebelum menyentuh disk; satu tema/ikon aktif; update hanya lewat store asal. Dev extension yang menimpa id terpasang (kasus Zed) **belum ada** — tidak ada jalur install lokal/dev sama sekali. | Tes id tidak cocok |
| Rollback | Ke versi sebelumnya yang tercatat, lewat persetujuan yang sama; target rollback bertukar sehingga bisa dibalik lagi. Rollback hanya sebatas record + download ulang versi lama dari katalog; bila katalog tidak lagi memuat versi itu, rollback tidak ditawarkan. | Tes rollback UI |
| Ekstensi rusak/corrupt di disk | Manifest/payload rusak: tema/ikon dilewati ke kandidat berikutnya atau bawaan, snippet kosong, auth fail-closed, record tetap tampil dan bisa di-uninstall. Belum ada tombol "repair/reinstall" satu klik; jalan keluarnya uninstall + install lagi. | Tes loader data + sync auth |
| Safe mode | Registry punya safe mode persisten (pihak ketiga mati efektif, pilihan switch tidak hilang) dan kini ada tombolnya di tab Installed; tema/ikon/snippet/auth menghormatinya. Belum ada pemicu otomatis (mis. crash berulang) dan belum ada flag CLI `--safe-mode` seperti editor lain. | Tes safe mode core + handler |
| Lisensi wajib | Manifest tanpa lisensi SPDX yang valid ditolak; katalog juga memvalidasi lisensi. | Tes manifest lisensi |
| Env/PATH dari sandbox | Guest tidak punya WASI: tidak ada akses env proses, PATH, filesystem, atau jaringan. Satu-satunya import adalah `env.get_variable` untuk variabel yang diizinkan, dengan secret ter-redaksi. | Tes import asing ditolak |

## Celah tersisa (belum dikerjakan, jangan diklaim selesai)

1. Verifikasi tanda tangan Ed25519 saat download (kunci publik resmi
   belum ditanam; baru checksum).
2. Record terpasang sebelum download selesai; kegagalan download
   tidak me-rollback record otomatis (notice menampilkan kegagalan).
3. Pemilihan linker/adapter per versi WIT — baru kontrak `0.1.0`;
   ekstensi API lebih baru ditolak, bukan dijalankan.
4. Dev/local extension (install dari folder lokal, override id sama).
5. Cache katalog persisten untuk Marketplace saat offline; katalog
   store kustom belum di-fetch (store kustom selalu unverified).
6. Isolasi proses untuk guest WASM; pemicu safe mode otomatis dan
   flag CLI safe mode.
7. Tombol repair/reinstall untuk payload corrupt; pembersihan
   staging `.{id}.tmp` yatim selain saat install berikutnya.
8. Auto-update berkala dan notifikasi update di luar panel.
