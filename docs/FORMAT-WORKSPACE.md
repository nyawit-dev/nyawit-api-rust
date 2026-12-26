# Format workspace dan collection

Model penyimpanan Nyawit API adalah model Bruno: workspace adalah
folder dengan `workspace.yml`, collection adalah folder dengan
`opencollection.yml`, request dan folder adalah file YAML
OpenCollection di pohon itu, dan environment adalah file YAML di bawah
`environments/`. Folder yang sama terbuka di Bruno dan di Nyawit API
tanpa langkah import/export. Penjelasan teknis Inggrisnya ada di
[BRUNO-WORKSPACE-MODEL.md](BRUNO-WORKSPACE-MODEL.md); dokumen ini
versi Bahasa Indonesianya untuk pemakai.

## Tata letak

```text
workspace-saya/
  workspace.yml            opencollection: 1.0.0, info {name, type: workspace},
                           collections [{name, path, remote?}], specs, docs
  .gitignore               milik Bruno, apa adanya
  collections/
    auth-service/
      opencollection.yml   info {name}, bundled: false,
                           extensions.bruno.ignore [node_modules, .git],
                           request.variables = variabel collection
      .gitignore
      environments/
        dev.yml            name + variables [{name, value|secret, description,
                           enabled, type}], extends opsional
      users/
        folder.yml         info {name, type: folder, seq}, request {auth: inherit}
        list-users.yml     info {name, type: http, seq}, http {method, url,
                           headers, params, body, auth}, settings, runtime
                           scripts, examples (respons tersimpan)
  environments/            environment workspace (global), bentuk file sama
    dev.yml
```

- Identitas adalah tempat file: workspace/collection/folder/request
  ditemukan dari path dan nama. Tidak ada ID/UUID yang ditulis ke file
  project. Di memori aplikasi menurunkan ID deterministik dari path
  folder dan rantai nama supaya tab terbuka dan history bisa merujuk
  request; rename/pindah di dalam aplikasi memetakan ulang rujukan itu.
- `info.seq` mengurutkan saudara kandung, folder dan request
  berselang-seling, seperti di Bruno.
- Kunci tak dikenal yang ditulis Bruno (misalnya `specs`, `docs`, atau
  field Bruno yang lebih baru) dipertahankan apa adanya saat manifest
  ditulis ulang.
- Path collection di `workspace.yml` relatif bila collection di bawah
  workspace, absolut bila di tempat lain — sama seperti yang ditulis
  Bruno. Entri `remote` mencatat repositori Git collection itu sendiri
  ("Connect to Git").

## Yang tidak ada di folder project

Sesi (tab terbuka), history, pilihan environment aktif, dan keadaan
lokal mesin lain hidup di luar folder workspace, di direktori data
aplikasi di bawah root keadaan per-workspace. Tidak ada file khusus
Nyawit yang ditulis ke folder workspace atau collection, jadi Bruno
membacanya sebagai miliknya sendiri.

Secret environment mengikuti Bruno: variabel secret ditulis sebagai
nama dengan `secret: true` tanpa nilai. Nilainya diisi di tiap mesin
dan disimpan di data aplikasi mesin itu (`.nyawit/env-secrets.json` di
root keadaan per-workspace, izin owner-only, berkunci workspace +
folder pemilik + environment + variabel), sehingga bertahan sesudah
restart tanpa pernah masuk file project, ekspor (kecuali sakelar
eksplisit "Include secrets" pada dialog ekspor), docs hasil generate,
atau git. Berbeda dengan penyimpanan Bruno, file ini tidak terenkripsi
— JSON polos yang dilindungi izin file saja.

## Format lama

- Folder `.bru` Bruno (dengan `bruno.json`) wajib dimigrasi ke YAML
  sebelum dibuka, di semua jalur masuk: membuka folder collection
  atau workspace yang memuatnya, beralih ke workspace itu, mulai
  dengan workspace itu aktif, clone/pull Git, import in-place, reload
  sesudah perubahan eksternal, dan menyimpan ke dalamnya. Dialog/
  banner migrasi memberi pilihan cadangan (menyala secara default):
  file `.bru` dan `bruno.json` disalin dulu ke
  `.nyawit/bru-backup-<timestamp>/` di dalam folder, termasuk secret
  apa adanya. Setuju berarti migrasi dengan progress rinci — pohon
  YAML di atas ditulis, file `.bru` yang digantikannya dihapus,
  `bruno.json` dibiarkan — lalu project terbuka dan dialog laporan
  hasil menampilkan hitungan per folder, file yang tidak bisa
  diimpor, dan lokasi cadangan. Batal tidak membuka project dan membiarkan folder
  persis seperti semula; tidak ada membuka tanpa migrasi, dan tidak
  ada migrasi diam-diam. CLI dan MCP menolak folder `.bru` lama
  dengan cara yang sama. Import file/folder `.bru` sebagai salinan
  terpisah: sumbernya tidak pernah disentuh.
- Workspace native Nyawit lama (`workspace.nyawit.yaml` plus file
  `*.nyawit.yaml` ber-UUID, warisan Rustman) dimigrasikan sekali,
  otomatis, saat dibuka: tata letak Bruno ditulis, file native
  dicadangkan di `.nyawit/native-backup-<millis>/` di dalam workspace,
  lalu dihapus. Deskripsi format lamanya ada di
  [WORKSPACE-FORMAT.md](WORKSPACE-FORMAT.md).
- Format import/export lain (Postman, OpenAPI, Insomnia, cURL) tidak
  berubah; membuka folder Bruno bukanlah import.

## Contoh respons tersimpan (example)

Respons bisa disimpan sebagai example bernama pada request-nya, seperti
di Bruno: dari aksi Save Response pada panel respons, dengan nama dan
deskripsi. Example disimpan di file request di bawah `examples:`
(`name`, `description`, `request {url, method, headers, params, body}`,
`response {status, statusText, headers, body {type, data}}`) — skema
Bruno, terbaca dan tertulis kedua aplikasi. Example tampil bersarang
di bawah request di sidebar dengan kode statusnya; membukanya
menampilkan request dan respons tersimpan, dan ia bisa di-rename,
dihapus, atau dicoba sebagai tab sementara yang tidak pernah ditulis
ke disk.

## Batas yang diakui

- CLI Bruno menjalankan folder collection, bukan root workspace;
  `nyawit-cli` menjalankan keduanya.
- Default tingkat folder pada `folder.yml` YAML (headers/auth/scripts
  selain `auth: inherit`) belum diwariskan; default `folder.bru` iya.
- `docs`, tags, dan assertions Bruno belum punya rumah penuh di
  aplikasi: assertions di file `.bru` menjadi komentar test script,
  field `docs` dilaporkan saat import.
- Auth Digest, NTLM, AWS SigV4, OAuth1, dan WSSE belum bisa dikirim;
  mengimpornya memberi peringatan, bukan membuang diam-diam.
- Provenans import collection (`source`) disimpan di memori dan di
  cadangan migrasi saja; file Bruno tidak punya tempat untuknya.
