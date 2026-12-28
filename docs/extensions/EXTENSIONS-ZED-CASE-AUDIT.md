# Audit kasus ekstensi ala Zed — celah jujur

> **Catatan keputusan (2026-12-25): SDK ekstensi dibatalkan.** Pemilik
> proyek memutuskan tanpa SDK sama sekali: stub `crates/nyawit-extension-api`
> dan contoh yang bergantung padanya sudah dihapus. Kontraknya WIT terbuka
> + CLI packaging/validator; lihat `EXTENSION-STANDARD.md` §6 dan §13.
> Sebutan SDK di dokumen historis ini bukan rencana aktif.

Dokumen ini memetakan kasus-kasus yang dihadapi sistem ekstensi Zed
(WIT berversi `since_v0.0.1` … `since_v0.8.0`, host memilih linker per
versi manifest, sandbox WASM, dev extension, lisensi wajib) ke keadaan
sistem ekstensi Nyawit API di branch `feature-experimental`.
**Penerapan ini belum sempurna.** Kolom "Keadaan" adalah fakta kode
saat audit ditulis, bukan klaim paritas dengan Zed.

## Tabel kasus

| Kasus | Keadaan di Nyawit | Bukti / tes |
|---|---|---|
| Install gagal / sebagian (download putus, arsip rusak) | Unpack ke folder staging unik `.{id}.tmp-<pid>-<n>` (unduhan bersamaan untuk id yang sama tidak berebut staging/backup, dan panel menolak aksi mutasi kedua untuk id yang sedang diunduh/di-repair/di-update); target lama baru diganti setelah manifest di dalam arsip cocok dengan katalog/plan yang disetujui (id, versi, kind, izin persis) dan payload-nya termuat, dengan backup yang dipulihkan bila rename gagal. Record memang terpasang sebelum download selesai (panel menampilkan pilihan yang disetujui), tetapi kegagalan download/install kini me-rollback record otomatis ke snapshot sebelum apply — fresh install yang gagal tidak meninggalkan record, update yang gagal memulihkan record lama persis — kecuali record berubah selama download (toggle/pin/uninstall), yang pilihannya tidak ditimpa. Notice panel menampilkan kegagalan dan rollback-nya. | Tes `install_package_bytes`, `rollback_record`, `rollback_failed_download` |
| Update | Plan prepare → approve → apply; izin baru diminta ulang; versi lama disimpan sebagai target rollback; pin ikut pindah pada update manual yang disetujui. Auto-update berkala menerapkan hanya yang bertanda tangan + tanpa izin baru + tidak ter-pin + di luar safe mode, sisanya dinotifikasi di luar panel. Payload baru diunduh sesudah record berubah (lihat celah di atas). | Tes UI ekstensi (install/update/rollback/pin) |
| Uninstall saat aktif | Record + grant dicabut, tema/ikon aktif kembali ke bawaan, auth berhenti menandatangani (tombstone mencegah default bangkit lagi), folder payload di disk dihapus. | Tes handler uninstall |
| Enable / disable | Switch persisten per record; satu tema dan satu paket ikon aktif (yang lain dimatikan di registry agar switch tidak berbohong); snippet/auth membaca flag yang sama; paket yang gagal dimuat membatalkan switch-nya. | Tes switch persisten + sync auth fail-closed |
| Versi API/WIT tidak cocok | Host kini mendukung **multi-versi ala Zed**: `0.1.x` (`wit/since_v0.1.0`, core-WASM di `src/host.rs`) dan `0.2.x` (`wit/since_v0.2.0`, WebAssembly Component Model di `src/component_host.rs`) melalui dispatcher `VersionedAuthExtension` (`load_versioned_auth_from_dir`). Versi di luar keduanya (mis. `0.3.0`) ditolak jujur (`UnsupportedApiVersion` / tidak installable). | Tes `component_host::tests::*`, manifest + katalog `installable()` |
| Sandbox crash / fuel habis | Wasmtime tanpa WASI; guest hanya boleh import `env.get_variable`; fuel + cap memori + cap ukuran modul/payload; guest gagal → pengiriman dibatalkan (fail-closed), tidak terkirim tanpa tanda tangan. Belum ada isolasi proses: crash native di host Wasmtime tetap bisa menjatuhkan aplikasi. | Tes host (import asing ditolak, fuel) |
| Registry tidak terjangkau / offline | Katalog terakhir tiap store (resmi + kustom) disimpan persisten di sesi beserta waktu fetch-nya; Marketplace offline menampilkan cache itu dengan label waktu fetch dan peringatan offline, ekstensi terpasang tetap jalan dari disk, default yang sudah di disk dipulihkan tanpa download. Membuka panel men-fetch ulang semua store aktif: sukses mengganti cache, gagal mempertahankan cache + notice store mana yang tidak terjangkau. Cache yang diedit tangan divalidasi ulang terhadap store-nya saat load (katalog store yang sudah dihapus / tidak lagi valid / mengklaim verified dari store kustom dibuang/dilucuti, stempel waktu fetch masa depan dibuang agar cache tidak membeku, dan hasil fetch untuk store yang sudah dihapus di tengah jalan tidak di-cache). Install dari cache tetap butuh koneksi untuk download paketnya. | Tes cache persisten + revalidasi, fetch gagal mempertahankan cache, listing store kustom |
| Checksum / signature gagal | SHA-256 diverifikasi sebelum unpack; salah → ditolak, instalasi lama utuh. Tanda tangan Ed25519 katalog resmi diverifikasi saat download terhadap kunci publik resmi yang ditanam di aplikasi (`nyawit-dev-2026`, dari `signing-key.pub` repo ekstensi) sebelum arsip diunduh: payload `store-id\|extension-id\|version\|sha256\|target-apps`, jadi katalog yang menukar arsip/checksum/versi/id ditolak meski checksum-nya cocok. Tanpa tanda tangan atau key-id asing dari store resmi juga ditolak. Store kustom belum punya kunci tertanam: hanya checksum, tetap unverified. Semua fetch (katalog/paket) melewati gerbang URL yang sama (HTTPS, HTTP hanya localhost, tanpa kredensial tertanam) dan fetch HTTPS menolak redirect turun ke HTTP. Katalog yang `yanked`/`target-apps`/`permissions`-nya salah tipe ditolak, bukan dibaca sebagai false/kosong; ekstensi yang `target-apps`-nya tidak menyebut nyawit-api tidak bisa dipasang di sini. | Tes checksum salah, vektor tanda tangan katalog resmi asli, tamper/unsigned/key asing, tolak sebelum download |
| Path traversal / symlink saat unpack | Sandbox WASM tidak mencakup ekstraksi arsip (kasus Zed). Unpack menolak path absolut/`..`, entri symlink/hardlink/device, dan membatasi jumlah entri + ukuran per file + total unpack; download dibatasi ukurannya. | Tes traversal, symlink, ukuran |
| Konflik id / versi / tema | Id paket harus sama dengan id katalog; id tidak valid ditolak sebelum menyentuh disk; satu tema/ikon aktif; update/rollback/repair hanya lewat store asal; id yang sama di beberapa store dimenangkan store asal record, lalu resmi, lalu kustom (kustom tidak bisa membayangi listing resmi). Dev/local extension ada: install dari folder lokal (tab Installed, pilih folder/path) lewat persetujuan izin yang sama, menimpa id terpasang yang sama (termasuk dari store) sesudah folder di-inspect ulang saat konfirmasi; copy ke staging dengan batas ukuran/entri yang sama dan payload wajib termuat, manifest folder wajib persis yang disetujui saat konfirmasi (folder yang berubah sesudah persetujuan ditolak, instalasi lama utuh), symlink/file khusus ditolak, `.git` tidak disalin, folder sumber tidak diubah, folder di dalam/melingkupi direktori ekstensi ditolak, record diterapkan hanya sesudah copy berhasil dan sumbernya menjadi `Local` (unverified, tidak update/rollback dari store sampai uninstall + install dari store lagi; payload store lama tidak disimpan untuk dipulihkan). | Tes id tidak cocok, install lokal (override, symlink, overlap, .git), handler lokal ask→confirm |
| Rollback | Ke versi sebelumnya yang tercatat, lewat persetujuan yang sama; target rollback bertukar sehingga bisa dibalik lagi. Rollback hanya sebatas record + download ulang versi lama dari katalog; bila katalog tidak lagi memuat versi itu, rollback tidak ditawarkan. | Tes rollback UI |
| Ekstensi rusak/corrupt di disk | Manifest/payload rusak: tema/ikon dilewati ke kandidat berikutnya atau bawaan, snippet kosong, auth fail-closed, record tetap tampil dan bisa di-uninstall. Health check (`check_installed_payload`: manifest cocok record id/kind/versi/izin, payload tema/ikon/snippet termuat, entry WASM utuh, folder/manifest/payload/entry symlink = corrupt) — dan permukaan tema/ikon/snippet benar-benar melewati pack corrupt walau payload-nya masih bisa di-parse (versi/izin tidak cocok) menandai corrupt di daftar + detail dan memberi tombol Repair/reinstall satu klik: download ulang persis versi terpasang dari store asal (pin/switch/rollback tidak bergerak, safe mode tetap mati efektif), record diterapkan hanya sesudah download terverifikasi berhasil; izin baru di rilis yang sama membuka persetujuan dulu, tidak diberikan oleh klik. Bila store tidak lagi menawarkan versi itu/yanked, repair ditolak jujur. | Tes health, repair core + handler (satu klik, izin baru, pin) |
| Safe mode | Registry punya safe mode persisten (pihak ketiga mati efektif, pilihan switch tidak hilang) dan kini ada tombolnya di tab Installed; tema/ikon/snippet/auth menghormatinya. Belum ada pemicu otomatis (mis. crash berulang) dan belum ada flag CLI `--safe-mode` seperti editor lain. | Tes safe mode core + handler |
| Lisensi wajib | Manifest tanpa lisensi SPDX yang valid ditolak; katalog juga memvalidasi lisensi. | Tes manifest lisensi |
| Env/PATH dari sandbox | Guest tidak punya WASI: tidak ada akses env proses, PATH, filesystem, atau jaringan. Satu-satunya import adalah `env.get_variable` untuk variabel yang diizinkan, dengan secret ter-redaksi. | Tes import asing ditolak |

## Celah tersisa (belum dikerjakan, jangan diklaim selesai)

1. ~~Verifikasi tanda tangan Ed25519 saat download~~ — selesai:
   kunci publik resmi ditanam, diverifikasi sebelum download
   (store kustom masih checksum saja, belum ada kunci store).
2. ~~Rollback record otomatis bila download/install gagal~~ —
   selesai untuk jalur konfirmasi panel; jalur repair/auto-update
   memang menerapkan record hanya sesudah download berhasil.
3. ~~Pemilihan linker/adapter per versi WIT~~ — selesai untuk
   `0.1.x` (core-WASM) dan `0.2.x` (WebAssembly Component Model)
   melalui `VersionedAuthExtension` + SDK `crates/nyawit-extension-api`
   + manifest multi-kapabilitas (`capabilities`, `themes`,
   `icon-themes`, `snippets`). Catatan jujur: target `wasm32-wasip2`
   belum terpasang di mesin build ini, sehingga tes end-to-end guest
   `.wasm` Component Model penuh belum dijalankan di CI lokal.
4. ~~Dev/local extension (install dari folder lokal, override id
   sama)~~ — selesai (lihat baris konflik id); batasnya: payload
   store yang ditimpa tidak disimpan, jadi kembali ke versi store
   adalah uninstall + install lagi, dan guest WASM auth yang
   berjalan masih yang bawaan aplikasi, bukan dari folder lokal.
5. ~~Cache katalog persisten + fetch katalog store kustom~~ —
   selesai (lihat baris offline); store kustom selalu unverified
   dan katalognya di-fetch dari URL store (atau `index.json` di
   bawahnya) dalam bentuk registry maupun JSON core, URL download
   relatif diselesaikan terhadap URL katalog.
6. Isolasi proses untuk guest WASM; pemicu safe mode otomatis dan
   flag CLI safe mode.
7. ~~Tombol repair/reinstall untuk payload corrupt~~ — selesai
   (lihat baris corrupt di atas); pembersihan staging
   `.{id}.tmp` yatim selain saat install berikutnya masih belum.
8. ~~Auto-update berkala dan notifikasi update di luar panel~~ —
   selesai: cek saat boot + tick berkala (interval 6 jam
   persisten), hanya update bertanda tangan, tanpa izin baru,
   tidak ter-pin dan di luar safe mode yang diterapkan otomatis;
   sisanya (pin/izin baru/unsigned/safe mode/kind berubah) dan
   payload corrupt yang baru terdeteksi dinotifikasi di luar
   panel (toast status + daftar notifikasi) sekali per versi.
   Batas jujur: sweep auto-update masih hanya katalog store
   resmi, jadi ekstensi store kustom tidak ikut auto-update
   otomatis (repair-nya jalan lewat katalog store asalnya);
   payload repair/auto-update diganti di disk sebelum record
   diterapkan, jadi bila record berubah selama download
   (pin/safe mode) payload dan record bisa tidak cocok sampai
   Repair dijalankan — notice-nya mengatakan itu.
