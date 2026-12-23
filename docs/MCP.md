# MCP Nyawit API — AI Bekerja Hanya di Collection yang Anda Centang

Nyawit API menyediakan *MCP server* (Model Context Protocol) supaya AI agent
seperti Claude Code, Claude Desktop, OpenCode, Cursor, atau VS Code bisa
membantu menulis API docs di dalam collection Anda: folder, request, contoh
response (*example*), dokumentasi Markdown, tests, dan environment collection.

Prinsipnya satu kalimat: **AI hanya boleh bekerja di collection yang Anda
centang di menu MCP, dengan izin yang Anda tetapkan untuk collection itu.**
Semua di luar itu — workspace, collection lain, secret, Git — tetap di tangan
Anda.

**Bawaannya mati.** Sakelar AI / MCP mati secara default, tidak ada collection
yang tercentang secara default, dan server MCP aplikasi tidak berjalan sama
sekali selama sakelar mati — tidak ada port yang mendengarkan. AI tidak bisa
apa-apa sebelum Anda menyalakan sakelarnya di **Settings > AI / MCP** dan
mencentang collection. Konfigurasi lama yang tersimpan menyala hanya karena
default versi sebelumnya akan dimatikan sekali saat pertama dibaca; centang
collection dan token Anda tetap tersimpan, Anda cukup menyalakan sakelarnya
sekali lagi bila memang ingin memakai MCP.

Dokumen ini menjelaskan konsepnya, alur pakai langkah demi langkah, contoh
konfigurasi untuk agent umum, daftar lengkap tool, izin, keamanan, contoh
prompt, pemecahan masalah, dan batas-batasnya yang jujur.

---

## 1. Konsep

### 1.1 Ranah AI hanya collection tercentang

- Anda yang membuat workspace dan collection. AI tidak bisa membuat,
  menghapus, membuka, atau mengubah workspace, dan tidak bisa membuat
  collection baru.
- Di **Settings > AI / MCP**, Anda mencentang collection mana saja yang boleh
  dikontrol AI. Boleh lebih dari satu; tiap collection tercentang mempunyai
  izinnya sendiri (lihat [bagian 5](#5-izin-per-collection)).
- Collection yang tidak tercentang **tidak terlihat** oleh AI: tidak muncul di
  daftar mana pun, tidak bisa disebut namanya, dan tidak bisa disentuh tool
  apa pun. Bagi AI, collection itu tidak ada.
- AI menyebut collection tujuan dengan *handle* yang diberikan aplikasi
  (misalnya `api-server-1a2b3c4d`), bukan path di disk. Handle tidak membuka
  path workspace Anda, dan path folder collection tidak pernah dikirim ke AI.
- Semua path item di dalam tool adalah path relatif di dalam collection,
  misalnya `auth/Login`. Path yang keluar dari folder collection ditolak
  (lihat [bagian 6](#6-keamanan-dan-pembatas)).

### 1.2 Workspace tetap milik manusia

Workspace adalah ranah manusia: membuat workspace dan collection, memilih
collection di menu MCP, mengatur izin, mengatur environment workspace, dan
memutuskan Git/commit/push. AI tidak punya tool untuk semua itu — bukan
dilarang oleh prompt, melainkan tool-nya memang tidak ada di registry. Apa
yang tidak ada tidak bisa dilanggar.

### 1.3 MCP satu-satunya jalur AI — logika PhotoCraft

Logikanya meniru PhotoCraft, dibangun sendiri dengan pembatas di atas:

- **Aplikasi sendiri yang menjadi MCP server.** Selama jendela Nyawit API
  terbuka **dan sakelar AI / MCP menyala**, aplikasi melayani agent di
  *loopback* (`127.0.0.1`, port bawaan
  47821, atau port bebas lain bila port itu terpakai): MCP *streamable HTTP*
  di `http://127.0.0.1:<port>/mcp` dengan token Bearer dari menu MCP, plus
  *control channel* JSON per baris di port yang sama untuk keadaan UI dan
  screenshot. Alamat dan token ditampilkan di **Settings > AI / MCP** untuk
  disalin ke konfigurasi agent.
- **Satu command registry.** GUI, server MCP aplikasi, control channel, dan
  bridge stdio semuanya menjalankan registry tool yang sama lewat pemeriksa
  izin yang sama. Apa yang bisa diklik manusia di ranah collection, itu yang
  bisa dipanggil AI — tidak lebih.
- **Bridge stdio menemukan jendela terbuka.** `nyawit-cli mcp` membaca
  `agent-connection.json` di data lokal aplikasi sebelum setiap panggilan
  tool. Bila aplikasi terbuka dan agent diizinkan, tool bekerja di jendela
  yang terbuka: perubahan AI langsung terlihat di layar Anda, tab dan sidebar
  ter-reload, dan tool UI (`ui.inspect`, `ui.screenshot`) menjawab. Bila
  aplikasi tertutup, perilaku sesuai pilihan Anda di menu MCP: bekerja
  *headless* (bawaan), membuka aplikasi lalu menjembatani ke sana, atau
  meminta agent menyuruh Anda membuka aplikasi. `--headless` selalu memaksa
  tanpa jendela; `--when-closed launch|headless|error` menimpa pilihan menu;
  `--bridge 127.0.0.1:<port>` menunjuk server aplikasi yang berjalan secara
  eksplisit. Sesi yang sudah headless tetap headless sampai agent
  me-restart-nya, supaya dokumen tidak berpindah di bawah agent.
- **Konfigurasi agent tidak memuat port/token untuk jalur stdio.** Bridge
  membaca alamat dan token dari data lokal aplikasi, jadi konfigurasi tetap
  bekerja sesudah aplikasi restart atau pindah port. Jalur HTTP langsung
  memakai alamat dan token Bearer yang Anda salin dari menu.
- Tidak ada jalur CLI untuk AI. Agent tidak diarahkan memakai CLI sebagai
  jalan pintas melewati menu MCP, izin, dan audit log.
- Setiap panggilan tool diperiksa ulang terhadap pilihan dan izin Anda di
  menu MCP **pada saat panggilan itu dijalankan**, bukan hanya saat sesi
  dimulai. Inilah yang membuat pencabutan centang langsung berlaku walaupun
  agent masih berjalan.
- Hasil kerja AI adalah file project biasa: YAML OpenCollection seperti Bruno,
  satu file `.yml` per request. Tidak ada format khusus AI. Aplikasi yang
  menulis YAML-nya dari parameter terstruktur; AI tidak menulis YAML mentah,
  sehingga file tetap valid dan bisa dibuka Bruno.
- Tidak ada AI di dalam aplikasi: tidak ada model bawaan, tidak ada chat AI,
  tidak ada kunci API. Aplikasi menyediakan pintunya; AI-nya dari luar,
  pilihan Anda.

### 1.4 CLI tetap untuk manusia

`nyawit-cli run`, `nyawit-cli docs`, dan `nyawit-cli git` tetap bekerja seperti
biasanya **untuk Anda**. Pembatasan collection berlaku untuk sesi AI lewat
MCP, bukan untuk Anda memakai CLI atau GUI. Satu-satunya subcommand yang
berhubungan dengan AI adalah `nyawit-cli mcp`, yaitu MCP server itu sendiri,
yang dijalankan oleh agent Anda memakai konfigurasi yang Anda salin dari menu
MCP.

### 1.5 Transport: HTTP dari aplikasi, stdio bridge, dua era protokol

Server aplikasi melayani MCP *streamable HTTP* (POST JSON-RPC ke `/mcp`,
sesi lewat header `Mcp-Session-Id`, autentikasi Bearer, hanya loopback,
Origin non-loopback ditolak) dan control channel JSON per baris di port yang
sama (permintaan pertama wajib `auth` dengan token, lalu `engine.commands`,
`engine.execute`, `ui.inspect`, `ui.screenshot`). Bridge stdio melayani
agent yang hanya bisa menjalankan proses. Keduanya melayani dua era protokol
MCP, diputuskan per request:

- **Legacy** (`initialize`, protocol version `2025-11-25`, `2025-06-18`,
  `2025-03-26`, `2024-11-05`) — dipakai kebanyakan agent saat ini.
- **Modern** (`2026-07-28`, `server/discover`, metadata `_meta` per request).

Anda tidak perlu mengatur apa pun soal ini; agent memilih eranya sendiri.
*Stdout* hanya membawa pesan MCP; pesan untuk manusia pergi ke *stderr*.

---

## 2. Alur pakai langkah demi langkah

Contoh patokannya: Anda punya API server dan ingin API docs-nya ditulis AI di
dalam sebuah collection.

1. **Buat collection.** Di Nyawit API, buat collection baru di workspace Anda
   (boleh masih kosong), misalnya `API Server`. Ini langkah manusia — AI
   tidak bisa membuat collection.
2. **Buka Settings > AI / MCP.** Di sana tampil daftar collection di workspace
   yang sedang Anda buka. Daftar ini hanya untuk Anda; AI tidak menerima
   daftar lengkapnya.
3. **Centang collection-nya.** Centang `API Server` sebagai collection yang
   boleh dikontrol AI. Bila perlu, centang juga collection lain — masing-masing
   dengan izinnya sendiri.
4. **Atur izin per collection.** Untuk tiap collection tercentang, tetapkan
   izin Baca, Tulis, Hapus, dan Kirim request, mode *read-only*, dan daftar
   *allowed hosts* untuk kirim request (lihat [bagian 5](#5-izin-per-collection)).
   Bawaan saat baru dicentang: Baca dan Tulis boleh; Hapus dan Kirim tidak.
   Untuk menulis API docs, bawaan itu sudah cukup. Nyalakan Kirim hanya bila
   Anda mau AI menguji request sungguhan, dan isi allowed hosts seperlunya.
5. **Salin konfigurasi MCP.** Di menu MCP tampil alamat server aplikasi dan
   tokennya. **Copy server configuration (HTTP)** menyalin konfigurasi
   menunjuk server aplikasi yang sedang berjalan (alamat + token Bearer);
   **Copy stdio configuration** menyalin konfigurasi bridge `nyawit-cli mcp`
   tanpa port/token — bridge menemukan jendela terbuka sendiri, dan bekerja
   headless bila aplikasi tertutup sesuai pilihan *When the app is closed* di
   menu yang sama. Jangan bagikan konfigurasi berisi token ke orang lain.
6. **Tempel ke agent.** Tempel konfigurasi ke agent pilihan Anda — contoh
   format untuk Claude Code, Claude Desktop, OpenCode, Cursor, dan VS Code ada
   di [bagian 3](#3-contoh-konfigurasi-mcp-untuk-agent-umum). Restart agent
   bila agent itu memerlukannya untuk memuat MCP server baru.
7. **Minta AI menulis API docs.** Beri prompt tugasnya (contoh lengkap di
   [bagian 7](#7-contoh-prompt-untuk-agent)). AI akan mulai dengan
   `collection.list_allowed` untuk melihat collection tercentang dan izinnya,
   lalu membuat folder per kelompok endpoint, request lengkap dengan
   params/headers/body/auth berbentuk `{{variable}}`, contoh response, docs,
   dan tests — semuanya hanya di dalam collection tercentang.
8. **Isi secret sendiri.** Bila request butuh token atau password, AI hanya
   menulis rujukannya, misalnya `{{token}}`. Anda yang menandai variabel itu
   sebagai secret dan mengisi nilainya di GUI. Nilai secret tidak pernah
   keluar ke AI (lihat [bagian 6](#6-keamanan-dan-pembatas)).
9. **Review diff.** Periksa hasilnya di GUI dan di Git diff seperti biasa.
   Hasil AI adalah file YAML project normal, jadi review-nya sama seperti
   review perubahan Anda sendiri. AI sendiri hanya bisa melihat
   `git.status`/`git.diff` yang tersaring ke collection itu; ia tidak bisa
   stage, commit, atau push.
10. **Commit sendiri.** Bila sudah puas, commit dan push dengan tangan Anda
    sendiri, lewat GUI atau CLI.
11. **Cabut akses bila selesai.** Hilangkan centang collection itu di menu MCP,
    atau tekan **Putuskan** untuk memutus sesi AI yang tersambung. Akses mati
    seketika: panggilan tool berikutnya ke collection itu ditolak, tanpa
    menunggu sesi agent berakhir. **Putuskan semua** mencabut seluruh akses
    aktif sekaligus (lihat [bagian 6.7](#67-pencabutan-seketika-dan-putusan-semua)).

Mencentang lagi hanya bisa dilakukan Anda di menu MCP. AI tidak punya tool
untuk mencentang, mengubah izin, atau menghidupkan kembali aksesnya.

---

## 3. Contoh konfigurasi MCP untuk agent umum

Ada dua bentuk sambungan, keduanya ke registry dan pembatas yang sama:

- **Server aplikasi (HTTP, jalur utama saat jendela terbuka):** agent
  menyambung ke `http://127.0.0.1:47821/mcp` (alamat persisnya tampil di
  menu MCP) dengan header `Authorization: Bearer <token-dari-menu-mcp>`.
  Perubahan AI langsung terlihat di jendela Anda dan tool UI tersedia.
- **Bridge stdio:** agent menjalankan `nyawit-cli mcp`. Konfigurasinya tidak
  memuat port/token; bridge membaca `agent-connection.json` sebelum setiap
  panggilan tool, menjembatani ke jendela terbuka bila ada, dan bekerja
  headless bila aplikasi tertutup. Contoh stdio di bawah masih memuat
  `NYAWIT_MCP_TOKEN` — itu didukung dan diperiksa ketat, tetapi boleh
  dihilangkan; tanpa itu bridge memakai token menu MCP dari data lokal
  aplikasi. Contoh HTTP per agent ada di akhir bagian ini.

Catatan umum:

- Bila `nyawit-cli` tidak ada di `PATH`, tulis path lengkapnya, misalnya
  `/home/anda/.local/bin/nyawit-cli` (Linux/macOS).
- **Windows:** perintahnya menunjuk berkas hasil instalasi `nyawit-cli.exe`.
  Bila tidak ada di `PATH`, tulis path lengkapnya dan ingat JSON mengharuskan
  garis miring terbalik ditulis ganda, misalnya
  `"C:\\Program Files\\Nyawit API\\nyawit-cli.exe"`.
- Token adalah kredensial lokal. Jangan commit file konfigurasi berisi token
  ke Git, dan jangan bagikan ke orang lain. Bila token diduga bocor, terbitkan
  token baru dari menu MCP — token lama langsung tidak berlaku — lalu perbarui
  konfigurasi agent.
- Mode *headless* bekerja tanpa GUI terbuka: bridge membaca pilihan dan
  izin Anda dari data lokal aplikasi dan memeriksanya pada setiap panggilan
  tool. Jadi centang yang Anda cabut di menu MCP tetap memutus akses headless
  pada panggilan berikutnya. Tool UI disembunyikan di mode headless.

### 3.1 Claude Code

Cara tercepat, dari terminal:

```sh
claude mcp add nyawit-api --env NYAWIT_MCP_TOKEN=<token-dari-menu-mcp> -- nyawit-cli mcp
```

Atau file `.mcp.json` di root project (atau konfigurasi pengguna Claude Code):

```json
{
  "mcpServers": {
    "nyawit-api": {
      "command": "nyawit-cli",
      "args": ["mcp"],
      "env": {
        "NYAWIT_MCP_TOKEN": "<token-dari-menu-mcp>"
      }
    }
  }
}
```

### 3.2 Claude Desktop

Di file `claude_desktop_config.json` (Settings > Developer > Edit Config),
lalu restart Claude Desktop:

```json
{
  "mcpServers": {
    "nyawit-api": {
      "command": "nyawit-cli",
      "args": ["mcp"],
      "env": {
        "NYAWIT_MCP_TOKEN": "<token-dari-menu-mcp>"
      }
    }
  }
}
```

Di Windows, `"command"` menjadi `"nyawit-cli.exe"` atau path lengkapnya
(seperti catatan Windows di atas).

### 3.3 OpenCode

Di `opencode.json` (root project atau `~/.config/opencode/opencode.json`).
Perhatikan bentuknya berbeda: kuncinya `mcp`, perintahnya satu array
`command`, dan environment variable-nya di `environment`:

```json
{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "nyawit-api": {
      "type": "local",
      "command": ["nyawit-cli", "mcp"],
      "enabled": true,
      "environment": {
        "NYAWIT_MCP_TOKEN": "<token-dari-menu-mcp>"
      }
    }
  }
}
```

### 3.4 Cursor

Di `.cursor/mcp.json` (project) atau `~/.cursor/mcp.json` (global):

```json
{
  "mcpServers": {
    "nyawit-api": {
      "command": "nyawit-cli",
      "args": ["mcp"],
      "env": {
        "NYAWIT_MCP_TOKEN": "<token-dari-menu-mcp>"
      }
    }
  }
}
```

### 3.5 VS Code

Di `.vscode/mcp.json` di workspace. Perhatikan kuncinya `servers` (bukan
`mcpServers`) dan ada `"type": "stdio"`:

```json
{
  "servers": {
    "nyawit-api": {
      "type": "stdio",
      "command": "nyawit-cli",
      "args": ["mcp"],
      "env": {
        "NYAWIT_MCP_TOKEN": "<token-dari-menu-mcp>"
      }
    }
  }
}
```

### 3.6 Menyambung ke server aplikasi (HTTP)

Jalur utama bila jendela Nyawit API terbuka. Alamat dan token persisnya ada
di **Settings > AI / MCP**; tombol **Copy server configuration (HTTP)**
menyalin bentuk JSON-nya. Per agent:

- **Claude Code:**
  `claude mcp add --transport http nyawit-api http://127.0.0.1:47821/mcp --header "Authorization: Bearer <token-dari-menu-mcp>"`
- **Cursor** (`.cursor/mcp.json`):
  `{"mcpServers": {"nyawit-api": {"url": "http://127.0.0.1:47821/mcp", "headers": {"Authorization": "Bearer <token-dari-menu-mcp>"}}}}`
- **VS Code** (`.vscode/mcp.json`):
  `{"servers": {"nyawit-api": {"type": "http", "url": "http://127.0.0.1:47821/mcp", "headers": {"Authorization": "Bearer <token-dari-menu-mcp>"}}}}`
- **OpenCode** (`opencode.json`):
  `{"mcp": {"nyawit-api": {"type": "remote", "url": "http://127.0.0.1:47821/mcp", "headers": {"Authorization": "Bearer <token-dari-menu-mcp>"}, "enabled": true}}}`
- **Claude Desktop** tidak menyambung HTTP lokal secara langsung; pakai
  konfigurasi stdio di atas — bridge-nya tetap menjembatani ke jendela
  terbuka, jadi hasilnya sama.

Server hanya mendengarkan `127.0.0.1`; tidak ada akses dari mesin lain.
Bila aplikasi ditutup, sambungan HTTP putus — agent stdio beralih headless
sesuai pilihan Anda, agent HTTP harus menyambung lagi saat aplikasi dibuka.

Setelah konfigurasi terpasang, minta agent memanggil `collection.list_allowed`
untuk memastikan sambungan hidup dan collection Anda terlihat. Bila daftarnya
kosong atau tool ditolak, lihat [bagian 8](#8-pemecahan-masalah).

---

## 4. Daftar tool

Registry berisi **44 tool** (42 tool collection + 2 tool jendela terbuka). Nama tool berbahasa Inggris (standar yang
diharapkan agent MCP); deskripsinya di bawah ini dalam Bahasa Indonesia.
Kolom **Izin** adalah kelompok izin per collection yang dibutuhkan tool itu
(lihat [bagian 5](#5-izin-per-collection)): **Baca**, **Tulis**, **Hapus**,
**Kirim**, atau **UI**. Tool Tulis dan Hapus juga ditolak bila collection dalam mode
*read-only*.

Hampir semua tool menerima parameter `collection` berisi *handle* dari
`collection.list_allowed`, dan path item relatif di dalam collection itu
(folder digabung dengan `/`, misalnya `auth/Login`; string kosong adalah root
collection bila yang diminta folder). Dua tool pertama tidak butuh collection:
`collection.list_allowed` dan `app.version` — keduanya tetap butuh token yang
valid dan MCP yang menyala.

### 4.1 Collection dan folder

| Tool | Guna | Izin |
|---|---|---|
| `collection.list_allowed` | Collection yang Anda centang di menu MCP, beserta izin AI per collection. Mulai dari sini; collection yang tidak terdaftar tidak ada bagi AI. | — |
| `app.version` | Nama dan versi Nyawit API. | — |
| `collection.info` | Nama, docs, tags, jumlah folder/request, dan environment collection dari satu collection tercentang. | Baca |
| `collection.tree` | Pohon folder dan request collection beserta path tiap item; path ini yang dipakai tool lain. | Baca |
| `collection.update_docs` | Menulis docs Markdown tingkat collection (opsional description/tags). | Tulis |
| `collection.variables` | Variabel `{{...}}` tingkat collection (non-secret menurut konstruksinya; nilai bernama kredensial termasking). | Baca |
| `collection.set_variable` | Menulis satu variabel collection non-secret, dengan description opsional. | Tulis |
| `collection.search` | Pencarian teks penuh di dalam collection ini saja: nama, path, URL, headers, params, body, scripts, docs, tags, dan example. Nilai kredensial termasking dan tidak bisa dicari. Mengembalikan path, field, dan cuplikan per temuan. | Baca |
| `collection.validate` | Memeriksa collection bisa di-parse, dan mendaftar `{{variable}}` yang dipakai request tetapi tidak didefinisikan environment maupun variabel collection. | Baca |
| `folder.create` | Membuat folder di dalam collection; parent `''` adalah root, parent bersarang dibuat seperlunya bila path penuh ditulis di `name` dengan `/`. | Tulis |
| `folder.update_docs` | Menulis docs Markdown, description, dan tags sebuah folder. | Tulis |
| `item.rename` | Mengganti nama folder atau request di dalam collection. | Tulis |
| `item.move` | Memindah folder atau request ke folder lain di collection yang sama. Pindah antar-collection tidak bisa. | Tulis |
| `item.clone` | Menduplikasi request (atau satu folder utuh) di dalam collection. | Tulis |
| `item.delete` | Menghapus folder (beserta isinya) atau request. | Hapus |

### 4.2 Request

| Tool | Guna | Izin |
|---|---|---|
| `request.list` | Semua request di collection (atau satu folder), dengan path, method, dan URL. | Baca |
| `request.get` | Satu request utuh: method, URL, params, headers, body, bentuk auth, scripts, assertions, examples, docs. Nilai kredensial termasking; rujukan `{{variable}}` tetap terlihat. | Baca |
| `request.create` | Membuat request di folder collection (folder `''` adalah root, dibuat bila perlu). Inilah cara API docs dibangun: satu request per endpoint, kredensial sebagai `{{variable}}`. Wajib: `name`, `method`, `url`. | Tulis |
| `request.update` | Mengubah hanya field yang diberikan; sisanya tetap. Aplikasi yang menulis YAML, jadi file tetap valid Bruno/OpenCollection. | Tulis |
| `request.send` | Mengirim satu request dengan environment collection; mengembalikan status, headers, body, timing, dan hasil test/assert. Localhost selalu boleh (bila izin Kirim menyala), host lain hanya bila Anda daftarkan di menu MCP. Nilai secret dipakai tetapi tidak pernah dikembalikan. | Kirim |
| `request.to_curl` | Request sebagai perintah curl dengan variabel ter-resolve dari environment collection; kredensial termasking. | Baca |
| `request.codegen` | Satu request sebagai kode siap jalan: `rust`, `kotlin`, `csharp`, `swift`, `node`, `python`, `javascript`, `go`, atau `curl`. Variabel ter-resolve dari environment collection; nilai kredensial dan secret termasking di kode yang dihasilkan, tidak pernah terbawa keluar. | Baca |
| `request.bulk_update` | Mengubah banyak request dalam satu batch semua-atau-tidak-sama-sekali: tiap entri menyebut path dan `patch` (field `request.update`) dan/atau `add_tags`/`remove_tags`. Satu path hilang, satu patch ditolak (termasuk kredensial literal), atau rename bertabrakan: tidak ada yang berubah. | Tulis |

Field yang boleh dibawa `request.create`/`request.update`: `name`, `method`
(`GET`/`POST`/`PUT`/`PATCH`/`DELETE`/`HEAD`/`OPTIONS`), `url` (boleh memakai
`{{variable}}`, misalnya `{{baseUrl}}/users`), `params`, `headers`,
`body_type` (`none`/`json`/`text`/`form`/`graphql`), `body`,
`graphql_variables`, `form_fields`, `auth_type`
(`none`/`basic`/`bearer`/`api_key`/`cookie`), `bearer_token`, `basic_user`,
`basic_pass`, `api_key_name`, `api_key_value`, `api_key_location`
(`header`/`query`), `pre_request_script`, `test_script` (tests gaya Bruno:
`test('nama', () => { expect(res.status).to.equal(200) })`), `assertions`,
`tags`, `docs` (Markdown), dan `description`. Field kredensial
(`bearer_token`, `basic_pass`, `api_key_value`, header kredensial) hanya boleh
berisi rujukan `{{variable}}`; nilai literal ditolak aplikasi.

### 4.3 Environment collection

| Tool | Guna | Izin |
|---|---|---|
| `environment.list` | Environment collection ini saja. Environment workspace milik Anda dan tidak pernah ditampilkan. | Baca |
| `environment.get` | Variabel satu environment collection. Nilai secret tidak pernah keluar: variabel secret hanya tampil nama dan `secret=true`, tanpa nilai. | Baca |
| `environment.create` | Membuat environment di dalam collection, dengan variabel awal non-secret opsional seperti `baseUrl`. | Tulis |
| `environment.set_variable` | Menulis satu variabel non-secret. Menandai variabel sebagai secret dan mengisi nilainya adalah pekerjaan Anda di GUI; sementara itu rujuk sebagai `{{nama}}`. | Tulis |
| `environment.delete_variable` | Menghapus satu variabel dari environment collection. | Hapus |
| `environment.delete` | Menghapus environment collection. | Hapus |

Tidak ada `environment.activate`: environment aktif adalah keadaan aplikasi di
tangan Anda. Saat `request.send`/`runner.run`, AI menyebut nama environment
collection yang mau dipakai untuk kiriman itu saja, tanpa mengubah pilihan
aktif Anda.

### 4.4 Runner

| Tool | Guna | Izin |
|---|---|---|
| `runner.run` | Menjalankan request (seluruh collection, satu folder, atau berdasarkan tags) dengan environment collection; mengembalikan laporan per request dengan lulus/gagal. Aturan host sama seperti `request.send`. Tidak ada yang di-commit atau di-push, selamanya. | Kirim |
| `runner.report` | Menjalankan seperti `runner.run` lalu menulis laporannya (`json`, `html`, atau `junit`) ke path di dalam collection. | Kirim |

### 4.5 Git (baca saja, tersaring collection)

| Tool | Guna | Izin |
|---|---|---|
| `git.status` | File berubah hanya di dalam collection ini, supaya AI melihat apa yang disentuh edit-nya. Git sendiri tetap milik Anda: tidak ada tool stage/commit/push. | Baca |
| `git.diff` | Diff belum ter-commit dari file di dalam collection ini saja (opsional satu path file relatif). | Baca |

### 4.6 Contoh response (example)

| Tool | Guna | Izin |
|---|---|---|
| `example.list` | Contoh response tersimpan milik sebuah request. | Baca |
| `example.get` | Satu contoh tersimpan secara utuh. | Baca |
| `example.create` | Menyimpan contoh response bernama pada request — jantungnya API docs. Wajib: `name`, `status`. | Tulis |
| `example.update` | Mengubah field satu contoh. | Tulis |
| `example.delete` | Menghapus satu contoh. | Hapus |
| `example.from_last_response` | Menyimpan response terakhir yang diterima `request.send` untuk request ini sebagai contoh bernama. | Tulis |

### 4.7 Import/export dan docs

| Tool | Guna | Izin |
|---|---|---|
| `collection.import` | Mengimpor isi file collection (Postman, OpenAPI/Swagger, Insomnia, HAR, Bruno/OpenCollection, native Nyawit) atau perintah curl/HTTPie ke collection ini, opsional di bawah satu folder. Semua-atau-tidak-sama-sekali: duplikat menolak seluruh impor. Kredensial literal di isi dibuang; pakai `{{variable}}`. Isi berjalan di dalam panggilan tool — tidak ada path disk yang dibaca. | Tulis |
| `collection.export` | Menulis collection ini sebagai `native`, `postman`, `openapi`, `openapi-yaml`, `bruno`, atau `har` ke path relatif di dalam collection. Secret tidak pernah disertakan; tidak ada opsi untuk menyertakannya. | Tulis |

| Tool | Guna | Izin |
|---|---|---|
| `docs.generate` | Menulis dokumentasi HTML mandiri untuk collection ini ke path di dalamnya (misalnya `docs/api.html`). Kredensial termasking di halaman. | Tulis |

### 4.9 Jendela terbuka (hanya saat aplikasi berjalan)

| Tool | Izin | Keterangan |
| --- | --- | --- |
| `ui.inspect` | UI | Keadaan jendela terbuka: status server, collection tercentang yang disebut, tab terbuka dan tab aktif. Tanpa path, tanpa secret. |
| `ui.screenshot` | UI | Screenshot PNG jendela terbuka, supaya AI melihat hasil kerjanya seperti Anda melihatnya. |

Keduanya hanya muncul dan bekerja saat jendela aplikasi terbuka dan izin
**UI** collection itu Anda nyalakan. Di mode headless keduanya disembunyikan.

### 4.9 Yang sengaja tidak ada

Tool berikut **tidak ada di registry**, jadi tidak ada izin yang bisa
membukanya:

- Workspace dan collection: membuat/menghapus/memindah workspace atau
  collection, daftar semua collection, mencentang collection, mengubah izin.
- Git yang mengubah apa pun: `git.stage`, `git.commit`, `git.branch_*`,
  `git.fetch`, `git.pull`, `git.push`, `git.discard`, `git.init`, `git.log`.
- Menjalankan perintah shell/program apa pun.
- Membaca atau menulis file di luar collection tercentang, termasuk
  import/export collection.
- Membaca nilai secret atau mengisi nilai secret.
- Mengubah pengaturan aplikasi (tema, bahasa, editor, update).
- Tool GUI: membuka tab, screenshot, melihat keadaan jendela (lihat
  [bagian 9](#9-batas-jujur)).

---

## 5. Izin per collection

Di menu MCP, tiap collection tercentang mempunyai izinnya sendiri. Izin tidak
menular antar-collection: collection A boleh ditulis AI, collection B hanya
boleh dibaca, itu sah. Mengubah izin berlaku seketika untuk panggilan tool
berikutnya.

| Izin | Isi | Bawaan saat collection baru dicentang |
|---|---|---|
| **Baca** (`read`) | info/tree/list/get, variabel, validasi, curl, environment (nilai secret tetap tidak keluar), `git.status`/`git.diff` | **boleh** |
| **Tulis** (`write`) | folder, request, example, docs, variabel collection dan environment non-secret, `docs.generate` | **boleh** |
| **Hapus** (`delete`) | `item.delete`, `example.delete`, `environment.delete_variable`, `environment.delete` | **tidak** |
| **Kirim** (`send`) | `request.send`, `runner.run`, `runner.report` (tetap diperiksa host-nya) | **tidak** |
| **UI** (`ui`) | dicadangkan untuk tool GUI tahap berikutnya; belum ada tool yang membutuhkannya | **tidak** |
| **Read-only** (`read_only`) | saklar yang menolak semua tool pengubah (Tulis dan Hapus) apa pun izin kelompoknya | **mati** |
| **Allowed hosts** (`allowed_hosts`) | daftar host yang boleh dikirimi request untuk collection ini, selain localhost | **kosong** |

Catatan:

- **Read-only** adalah rem tangan per collection: nyalakan bila AI hanya boleh
  membaca dan memberi saran, tanpa mengubah file apa pun di collection itu.
  Collection tercentang lain tidak terpengaruh. Baca dan Kirim tidak diblokir
  read-only; yang diblokir adalah pengubahan file.
- **Allowed hosts** menentukan ke mana `request.send`/`runner.run` boleh
  pergi. `localhost`, `127.0.0.1`, dan `::1` selalu boleh **bila izin Kirim
  menyala**. Host lain — misalnya server staging Anda — hanya boleh bila Anda
  menuliskannya di daftar allowed hosts collection itu di menu MCP. Host yang
  belum diizinkan ditolak dengan pesan jelas; AI tidak bisa memberi izin untuk
  dirinya sendiri, dan tidak ada dialog persetujuan yang menunggu di mode
  headless.
- Izin Kirim menyala tidak berarti AI bisa mengirim ke mana saja: izin Kirim
  membuka tool-nya, allowed hosts membatasi tujuannya. Keduanya harus lolos.
- AI melihat izin efektifnya lewat `collection.list_allowed`, termasuk
  allowed hosts dan keadaan read-only, supaya ia tahu batasnya sebelum
  bekerja. Pesan penolakan izin juga menyebut izin apa yang kurang, supaya AI
  bisa meminta Anda menyalakannya di menu MCP alih-alih menebak.

---

## 6. Keamanan dan pembatas

Batasnya ditegakkan kode, bukan janji di prompt. Bagian ini menjelaskan
pembatasnya satu per satu.

### 6.1 Batas path: satu folder collection per panggilan

- Setiap panggilan tool ditujukan ke satu collection tercentang dan diperiksa
  terhadap daftar centang Anda saat itu juga. Handle collection yang tidak
  tercentang diperlakukan sama seperti tidak ada.
- Semua path item adalah path relatif di dalam folder collection tujuan.
  Path absolut, path yang keluar lewat `../`, dan symlink yang menunjuk keluar
  folder collection ditolak sebelum tool jalan: target (atau leluhur terdekat
  yang ada) harus ter-canonicalize di dalam root collection.
- Keluaran file (`runner.report`, `docs.generate`) juga path relatif di dalam
  collection, dengan pemeriksaan yang sama. Tidak ada tool yang menulis ke
  folder workspace, collection lain, home Anda, atau sistem.

### 6.2 Secret tidak pernah keluar

- Nilai secret environment tidak dikembalikan tool mana pun. Di
  `environment.get`, variabel secret hanya tampil sebagai nama dan
  `secret=true`, tanpa nilai.
- Kredensial di request termasking di `request.get`, `request.to_curl`,
  `docs.generate`, laporan runner, dan audit log. Rujukan `{{variable}}`
  tetap terlihat, karena itu bukan secret.
- Saat `request.send`/`runner.run`, nilai secret dipulihkan dari penyimpanan
  secret lokal aplikasi dan dipakai untuk kiriman itu, tetapi tidak pernah
  dikembalikan ke AI dalam hasil tool. Header response yang bernama
  kredensial juga termasking.
- Secret tidak ditulis ke file project. Nilainya tinggal di data lokal
  aplikasi, seperti secret environment pada umumnya di Nyawit API.

### 6.3 Kredensial hanya sebagai `{{variable}}`

AI hanya boleh menulis kredensial sebagai rujukan variabel. Field
`bearer_token`, `basic_pass`, `api_key_value`, dan header kredensial yang
berisi nilai literal ditolak aplikasi dengan pesan bahwa field itu hanya boleh
berisi rujukan `{{variable}}` dan Anda yang mengisi nilainya di GUI. Begitu
juga `environment.set_variable` menolak variabel yang sudah Anda tandai
secret: menandai secret dan mengisi nilainya adalah pekerjaan manusia. AI
boleh membuat nama variabelnya dan merujuknya sebagai `{{token}}` di request.

### 6.4 Command terlarang memang tidak ada

Tidak ada tool shell, tidak ada tool workspace, tidak ada tool membuat
collection, tidak ada tool Git pengubah, tidak ada tool mengubah menu MCP atau
izin, tidak ada tool membaca/mengisi secret, dan tidak ada tool pengaturan
aplikasi (daftar lengkapnya di [bagian 4.8](#48-yang-sengaja-tidak-ada)).
Format file dijaga aplikasi: AI mengubah data lewat parameter terstruktur,
aplikasi yang menulis YAML, jadi AI tidak bisa menyisipkan YAML mentah atau
field khusus di luar skema OpenCollection.

### 6.5 Audit log

Setiap panggilan tool dicatat di audit log: waktu, tool, collection tujuan,
argumen (dengan nilai bernama kredensial termasking — rujukan `{{variable}}`
tetap tercatat apa adanya), dan hasil sukses/gagal beserta pesan errornya.
Audit log tersimpan di data lokal aplikasi sebagai `mcp-audit.jsonl` (satu
objek JSON per baris, izin file pemilik-saja di Unix) dan bisa dilihat dari
menu MCP. Maskingnya tidak hanya berdasarkan nama field: baris header/param
bernama kredensial, serta bentuk kredensial di dalam teks bebas (diff Git,
perintah curl, body JSON, query string), ikut termasking. Penulisan log
dikunci antar-proses supaya sesi GUI dan sesi headless yang bersamaan tidak
saling merusak baris, dan log berotasi pada 1 MiB ke `mcp-audit.jsonl.1`
(satu generasi lama dipertahankan) supaya tidak tumbuh tanpa batas. AI
tidak punya tool untuk membaca, mengubah, atau menghapusnya. Perubahan file oleh AI juga
terlihat biasa di Git diff Anda, karena hasilnya file project normal; audit
log melengkapi, bukan menggantikan, riwayat Git.

### 6.6 Token lokal

- Menu MCP menerbitkan token lokal; konfigurasi yang Anda salin membawanya di
  environment variable `NYAWIT_MCP_TOKEN`. MCP server memvalidasi token itu
  terhadap data lokal aplikasi sebelum menerima panggilan tool apa pun.
- Token salah, kosong, atau MCP dimatikan di menu MCP berarti semua tool
  ditolak. Server tetap berbicara MCP supaya agent menerima pesan error yang
  jelas dan bisa ditindaklanjuti, bukan proses mati tanpa penjelasan.
- Token saja tidak membuka collection apa pun. Collection yang bisa diakses
  tetap ditentukan centang dan izin Anda, diperiksa pada setiap panggilan.
  Token bocor pun tidak membuka collection yang tidak tercentang.
- Pilihan centang, izin, dan token disimpan di data lokal aplikasi
  (`mcp.json`, dengan izin file pemilik-saja di Unix), **bukan** di file
  workspace/collection. Dengan begitu pilihan Anda tidak ikut ter-commit dan
  tidak bisa diubah AI lewat tool.
- MCP berjalan lewat stdio di mesin yang sama; tidak ada port publik terbuka
  dan tidak ada jalur jaringan dari luar mesin.

### 6.7 Pencabutan seketika dan Putuskan semua

- **Menghilangkan centang** satu collection: akses AI ke collection itu mati
  seketika. Panggilan berikutnya ke collection itu ditolak dan collection itu
  hilang dari `collection.list_allowed`. Collection tercentang lain tetap
  jalan sesuai izinnya.
- **Putuskan** di menu MCP memutus sesi AI yang tersambung: sesi yang dimulai
  sebelum pemutusan ditolak pada panggilan berikutnya dan harus menyambung
  ulang dengan konfigurasi segar.
- **Putuskan semua** mencabut seluruh akses aktif sekaligus — jalan darurat
  bila Anda ingin semua AI berhenti sekarang juga.
- **Mematikan MCP** di menu MCP membuat server menolak semua panggilan tool
  pada pemeriksaan berikutnya.
- Mencabut akses tidak merusak apa pun: file yang sudah diubah AI tetap file
  biasa di dalam collection, bisa Anda review atau kembalikan lewat Git.

---

## 7. Contoh prompt untuk agent

Prompt berikut mengandaikan konfigurasi MCP sudah terpasang (bagian 3) dan
collection sudah dicentang dengan izin Baca + Tulis. Sesuaikan nama endpoint
dengan API Anda.

### 7.1 Membangun API docs utuh dari nol

```text
Kamu tersambung ke Nyawit API lewat MCP. Panggil collection.list_allowed dulu
dan bekerja hanya di collection yang terdaftar di sana.

Tulis API docs lengkap untuk API server saya di collection itu:

- Buat environment collection "staging" dengan variabel baseUrl =
  https://staging.contoh.id dan variabel token dirujuk sebagai {{token}}
  (jangan isi nilai token; saya yang mengisi secret-nya di GUI).
- Buat folder "auth" berisi request Login (POST {{baseUrl}}/auth/login,
  body JSON email dan password sebagai {{email}} dan {{password}}) dan
  Profil Saya (GET {{baseUrl}}/auth/me, bearer {{token}}).
- Buat folder "users" berisi Daftar Pengguna (GET {{baseUrl}}/users dengan
  query page dan limit), Detail Pengguna (GET {{baseUrl}}/users/{{userId}}),
  Buat Pengguna (POST {{baseUrl}}/users), Perbarui Pengguna
  (PUT {{baseUrl}}/users/{{userId}}), dan Hapus Pengguna
  (DELETE {{baseUrl}}/users/{{userId}}). Semua request users memakai
  bearer {{token}}.
- Tiap request: docs Markdown singkat (tujuan, parameter, bentuk response),
  contoh response sukses 200/201 dan contoh error 401/404 yang realistis,
  serta test script yang memeriksa status dan bentuk body.
- Tulis docs tingkat collection: ringkasan API, cara autentikasi, dan
  konvensi error.
- Terakhir panggil collection.validate dan laporkan variabel apa saja yang
  belum terdefinisi, lalu git.status supaya saya tahu file apa yang berubah.

Aturan: kredensial hanya sebagai {{variable}}, jangan pernah menulis nilai
token/password literal. Jangan menghapus apa pun. Jangan commit — saya yang
review dan commit sendiri.
```

### 7.2 Menguji lalu menyimpan contoh dari response asli

Butuh izin Kirim menyala dan host tujuan ada di allowed hosts (localhost
selalu boleh).

```text
Di collection Nyawit API yang tercentang, kirim request "users/Daftar
Pengguna" memakai environment "staging" lewat request.send. Bila statusnya
200, simpan response aslinya sebagai contoh bernama "200 OK (staging)" lewat
example.from_last_response. Bila gagal, laporkan status dan body-nya apa
adanya dan jangan mengubah request-nya dulu.
```

### 7.3 Review tanpa mengubah (cocok untuk mode read-only)

```text
Baca collection Nyawit API yang tercentang lewat collection.tree dan
request.get untuk tiap request. Laporkan: endpoint mana yang belum punya
docs, belum punya contoh response, atau belum punya test; variabel
{{...}} apa saja yang belum terdefinisi menurut collection.validate.
Jangan mengubah file apa pun.
```

---

## 8. Pemecahan masalah

### 8.1 Token invalid / "not connected"

Gejala: agent tersambung tetapi setiap tool menjawab token hilang atau tidak
valid, atau server menulis `token missing or invalid` ke stderr.

Penyebab dan perbaikan:

- Konfigurasi agent belum berisi `NYAWIT_MCP_TOKEN`, atau tokennya token lama
  sesudah Anda menerbitkan token baru / menekan Putuskan. Salin konfigurasi
  segar dari **Settings > AI / MCP** dan perbarui konfigurasi agent, lalu
  restart agent.
- MCP dimatikan di menu MCP. Nyalakan kembali, lalu sambungkan ulang agent.
- Token tertempel dengan spasi atau tanda kutip berlebih. Tempel ulang persis
  dari tombol salin konfigurasi.

Ingat: token yang benar saja tidak cukup — collection juga harus tercentang.

### 8.2 Collection tidak terlihat

Gejala: `collection.list_allowed` mengembalikan daftar kosong, atau collection
Anda tidak ada di daftarnya.

- Collection belum dicentang di **Settings > AI / MCP**. Centang dulu; AI
  memang tidak bisa melihat collection yang tidak tercentang, dan tidak bisa
  mencentang sendiri.
- Anda mencentang collection di workspace lain. Pilihan berlaku untuk
  workspace yang sedang dibuka; pindah workspace tidak otomatis memberi AI
  akses ke collection beranama sama di workspace lain. Buka workspace yang
  benar dan centang di sana.
- Centang baru saja dicabut atau Putuskan semua baru ditekan. Centang lagi di
  menu MCP bila memang mau dibuka kembali.
- Agent memakai konfigurasi/token dari instalasi lain. Pastikan konfigurasi
  agent berasal dari menu MCP aplikasi yang sama dengan yang Anda buka.

### 8.3 Izin ditolak

Gejala: tool menjawab pengguna belum memberi izin yang dibutuhkan tool itu
untuk collection ini.

- Izin kelompoknya memang mati. Bawaan Hapus dan Kirim adalah mati; nyalakan
  di menu MCP untuk collection itu bila Anda memang mengizinkannya.
- Collection dalam mode read-only, sehingga tool Tulis/Hapus ditolak apa pun
  izin kelompoknya. Matikan read-only di menu MCP bila AI boleh mengubah.
- Izin diubah berlaku seketika, jadi sesudah menyalakan izin AI bisa langsung
  mencoba lagi tanpa menyambung ulang.

### 8.4 Host belum diizinkan

Gejala: `request.send`/`runner.run` ditolak karena host tujuan belum
diizinkan, padahal izin Kirim sudah menyala.

- Localhost (`localhost`, `127.0.0.1`, `::1`) selalu boleh bila izin Kirim
  menyala. Host lain harus Anda tulis di **allowed hosts** collection itu di
  menu MCP, misalnya `staging.contoh.id`.
- Periksa nilai `{{baseUrl}}` di environment collection yang dipakai AI:
  host yang diperiksa adalah host hasil resolve URL-nya.
- Menambah allowed host adalah keputusan Anda di menu MCP; AI tidak bisa
  mengizinkan host untuk dirinya sendiri.

### 8.5 Collection masih `.bru` legacy

Gejala: tool menjawab collection masih legacy `.bru` dan Anda harus membuka
dan memilih migrasi dulu.

Collection `.bru` lama tidak disentuh AI sama sekali — tidak ada migrasi
diam-diam. Buka collection itu di Nyawit API, setujui dialog migrasi ke YAML
OpenCollection, lalu centang collection hasil migrasinya di menu MCP. Sesudah
itu AI bekerja di file YAML seperti biasa.

### 8.6 Agent tidak menemukan `nyawit-cli`

Gejala: agent gagal menjalankan MCP server (`command not found` dan
sejenisnya).

- Pastikan `nyawit-cli` terpasang dan ada di `PATH` proses agent, atau tulis
  path lengkapnya di konfigurasi.
- Di Windows perintahnya `nyawit-cli.exe`; bila memakai path lengkap di JSON,
  garis miring terbalik ditulis ganda:
  `"C:\\Program Files\\Nyawit API\\nyawit-cli.exe"`.

---

## 9. Batas jujur

Supaya tidak ada yang dikira bisa padahal belum:

- **Git hanya status dan diff.** AI bisa melihat file berubah dan diff yang
  tersaring ke collection tercentang (`git.status`, `git.diff`). Stage,
  commit, branch, fetch, pull, push, discard, init, dan log tidak ada
  tool-nya; semuanya tetap pekerjaan Anda. Alasannya: repo Git biasanya
  berakar di workspace, di atas semua collection, jadi commit dari sesi
  collection bisa ikut membawa perubahan collection lain. Review dan commit
  oleh Anda juga memastikan hasil AI selalu melewati mata Anda dulu.
- **Environment workspace tidak terlihat.** AI hanya melihat environment di
  dalam collection tercentang. Environment workspace dipakai bersama collection
  lain dan tinggal di luar folder collection, jadi tetap tangan manusia dan
  tidak muncul di tool mana pun.
- **Secret diisi manusia.** AI membuat nama variabel dan merujuknya sebagai
  `{{token}}`; menandai variabel sebagai secret dan mengisi nilainya Anda
  lakukan di GUI. Nilai secret tidak pernah keluar ke AI, termasuk lewat
  hasil kirim request, curl, docs, dan audit log.
- **Tool UI hanya melihat, tidak menggerakkan.** `ui.inspect` dan
  `ui.screenshot` menunjukkan jendela terbuka; AI tidak bisa mengklik,
  mengetik, atau membuka tab lewat tool. Perubahan AI masuk lewat tool
  collection dan langsung ter-reload di jendela; bila ada edit tab Anda yang
  belum tersimpan, reload ditahan dan status bar memberitahu, supaya edit
  Anda tidak tertimpa.
- **AI tidak membuat collection dan tidak memilih collection.** Anda membuat
  collection-nya dulu (boleh kosong), mencentangnya di menu MCP, barulah AI
  mengisi isinya.
- **Import/export bukan urusan AI.** Bila ingin membangun docs dari file
  OpenAPI, Anda yang meng-import-nya menjadi collection dulu, lalu mencentang
  collection hasil import itu di menu MCP.
- **Kirim request dibatasi host.** Tanpa izin Kirim dan allowed hosts dari
  Anda, AI tidak bisa mengirim request ke server mana pun selain — bila Kirim
  menyala — localhost.
- **Satu mesin, loopback saja.** Server aplikasi hanya mendengarkan
  `127.0.0.1` dan menolak Host/Origin non-loopback. Tidak ada akses dari
  mesin lain, dan tidak ada broker/proxy jarak jauh yang didukung.

---

## Dokumen terkait

- [FORMAT-WORKSPACE.md](FORMAT-WORKSPACE.md) — format workspace dan
  collection YAML yang ditulis tool MCP.
- [SCRIPTING.md](SCRIPTING.md) — script pre-request/test yang bisa
  ditulis AI di dalam collection tercentang.
- [GRPC.md](GRPC.md) — klien gRPC dan batasnya.
- [DISTRIBUSI.md](DISTRIBUSI.md) — paket rilis, pembaruan, dan rollback.
- [LISENSI.md](LISENSI.md) — lisensi gabungan GPL-3.0-or-later dan MIT.
