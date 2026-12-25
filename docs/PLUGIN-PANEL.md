# Plugin Panel Bebas — Rancangan

Ekstensi `ui` bisa membuka panelnya sendiri di empat tempat, mirip
VS Code. Host yang memegang chrome (judul, Refresh, Close, ukuran
dock); guest hanya mengirim isi deklaratif `UiTree` lewat
`render-view` dan menerima `on-ui-event`. Guest tidak pernah
menggambar langsung ke jendela, tidak bisa menahan panel tetap
terbuka, dan tidak bisa keluar dari dock-nya.

## Deklarasi

Di `extension.toml`, setiap `[[views]]` memilih dock lewat
`location`:

```toml
kind = "ui"
permissions = ["ui.panel"]

[[views]]
id = "demo.sidebar"
title = "Demo Sidebar"
location = "sidebar"

[[views]]
id = "demo.bottom"
title = "Demo Bottom"
location = "panel"

[[views]]
id = "demo.tab"
title = "Demo Tab"
location = "tab"

[[views]]
id = "demo.dialog"
title = "Demo Dialog"
location = "dialog"
```

| `location` | Tempat | Perilaku |
| --- | --- | --- |
| `sidebar` (default) | Dock kanan 320px di samping area request | Beberapa panel bertumpuk, area request tetap hidup |
| `panel` | Dock bawah 240px di atas status bar | Beberapa panel bertumpuk |
| `tab` | Area utama, seperti tab editor | Satu view workspace aktif |
| `dialog` | Kartu modal di tengah | Di atas scrim, ditutup dari chrome host |

Alias lama tetap diterima: `right` → `sidebar`, `bottom` →
`panel`, `workspace`/`request-tab`/`response-tab` → `tab`,
`modal` → `dialog`. Location lain ditolak validator manifest
dengan pesan yang menyebut empat pilihan resmi.

## Cara membuka

1. Detail ekstensi di menu Extensions: satu tombol per view,
   labelnya menyebut dock tujuan.
2. Command palette (Ctrl+K): ketik `Open panel` atau judul
   view-nya; sublabel menunjukkan ekstensi dan location.
3. `[[commands]]` ekstensi tetap jalan seperti sebelumnya.

Membuka view yang sudah terbuka tidak menggandakan panel; ia
me-refresh isinya. Setiap panel punya Refresh dan Close sendiri.

## Siklus hidup dan batas

1. Panel hanya bisa dibuka untuk ekstensi `ui` aktif dengan izin
   `ui.panel` yang sudah disetujui user. Safe mode, disable, dan
   uninstall menutup semua panel ekstensi itu seketika.
2. Isi panel adalah `UiTree` deklaratif yang divalidasi host
   (batas node/kedalaman/ukuran sama seperti view workspace).
   Aksi tombol kembali sebagai `on-ui-event`; guest membalas
   tree baru atau `None` untuk render ulang.
3. Variabel yang diterima guest hanya `[[settings]]` ekstensi itu
   sendiri. Secret environment, isi collection, dan file user
   tidak pernah masuk ke panel tanpa izin terpisah yang memang
   sudah ada di matriks permission.
4. Ukuran dock ditentukan host. Guest tidak bisa meminta jendela
   sendiri, posisi bebas, atau selalu-di-atas; "bebas" artinya
   bebas memilih dock dan isi, bukan bebas menguasai layar.
5. Panel tidak persisten antar restart: yang dibuka user yang
   tampil, sama seperti panel VS Code yang tidak dipin.

## Custom apa saja

Di dalam dock-nya, guest bebas menyusun `UiTree`: teks, heading,
tombol aksi, input, checkbox, daftar, tabel, kartu, pemisah, dan
komponen deklaratif lain yang renderer host dukung. Kombinasi
dengan kontribusi lain memberi cakupan penuh:

1. `[[views]]` — panel sidebar/bawah/tab/dialog (dokumen ini).
2. `[[commands]]` — perintah di command palette dan detail.
3. `[[settings]]` — halaman pengaturan ekstensi di detailnya.
4. Slot komponen `sidebar.footer`, `request.banner`,
   `response.header`, `status.badge` — sisipan kecil di chrome.
5. Kind lain (`auth`, `transform`, `importer`, …) untuk logika.

Contoh siap pakai: `examples/extensions/panel-demo/`.
