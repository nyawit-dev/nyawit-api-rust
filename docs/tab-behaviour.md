# Perilaku tab & pane — pemetaan Bruno / Postman → Nyawit API

Dokumen ini adalah hasil analisa menyeluruh perilaku tab di Bruno dan
Postman, keputusan pemetaannya ke Nyawit API, dan aturan yang wajib
konsisten di semua jalur masuk (klik sidebar, menu konteks, shortcut,
menu overflow, restore sesi). Aturan intinya satu kalimat:

> **Klik request di sidebar selalu membuka tab-nya atau memfokuskan tab
> yang sudah terbuka. Tidak ada keadaan di mana klik itu diam saja.**

## 1. Analisa referensi

### Postman

- Klik request di sidebar membuka *preview tab* yang menggantikan tab
  preview sebelumnya yang tidak sibuk (tidak dirty, tidak sedang
  diedit). Tab yang dirty/sibuk tidak diganggu: klik berikutnya membuka
  tab baru.
- Setting **"Always open request in new tab"** mematikan preview:
  setiap klik membuka tab baru.
- Klik kanan request → **Open in New Tab**; `Ctrl+Shift+click` dan
  double-click di sidebar juga membuka tab baru.
- Menutup tab dirty memunculkan prompt simpan (Save / Don't Save /
  Cancel).
- Menu tab: Duplicate, Close, Close All but Current, Close All,
  Force Close (menutup tanpa prompt).
- Tab bisa di-drag untuk reorder.
- Dropdown **recently closed** untuk membuka lagi tab yang ditutup.
- `Ctrl+T` tab baru, `Ctrl+W` tutup tab aktif.

### Bruno

- Klik request memanggil `addTab`/`focusTab`: sudah terbuka → fokus ke
  tab itu; belum terbuka → tab ditambah dan difokuskan. Tidak ada
  preview tab, tidak ada tab yang digantikan diam-diam.
- Menu konteks tab: New Tab, Clone Tab, Close Tab, Close Tabs to the
  Left, Close Tabs to the Right, Close All Tabs, Close Saved Tabs.
- Menutup banyak tab sekaligus: tab unsaved di-auto-save dulu sebelum
  batch close (tidak ada prompt per tab).
- Halaman khusus (mis. settings/collection page) disembunyikan saat tab
  ditambah atau difokuskan — pengguna selalu mendarat di request.
- Tab contoh (example) membuka tab read-only tersendiri, satu per
  contoh.

### Pane request/response (Bruno & Postman)

- Tidak ada ikon mata untuk menyembunyikan pane di Bruno maupun
  Postman. Pane ditutup/dibuka dengan **drag divider sampai mentok ke
  tepi**, dan orientasi split diganti dengan **ikon layout split
  standar** (two-pane vertikal/horizontal di Postman, layout toggle di
  Bruno).

## 2. Keputusan pemetaan ke Nyawit

Model dasar yang dipilih adalah **Bruno** (klik = buka/fokus, tidak ada
preview tab yang menggantikan tab lain), ditambah kelengkapan Postman
yang tidak bertentangan. Alasan menolak preview tab Postman: tab yang
digantikan diam-diam adalah sumber bug "tab hilang / tidak bisa dibuka
lagi", dan model data Nyawit memang mengikuti Bruno.

| Perilaku | Bruno | Postman | Nyawit (diterapkan) |
|---|---|---|---|
| Klik sidebar, belum terbuka | tambah tab + fokus | preview tab | tambah tab + fokus |
| Klik sidebar, sudah terbuka | fokus tab itu | fokus / ganti preview | fokus tab itu (tidak duplikat) |
| Klik sidebar, tab dirty terbuka | fokus, dirty utuh | tab dirty tidak diganggu | fokus, dirty utuh, tidak pernah digantikan |
| Tutup tab lalu klik request sama | buka lagi | buka lagi | **buka lagi — selalu** (tes regresi pesan) |
| Klik kanan sidebar | menu konteks | Open in New Tab | menu konteks dengan **Open** + **Open in New Tab** di atas |
| `Ctrl+Shift+click` sidebar | — | tab baru | tab baru (kopi kedua, `saved_as` sama) |
| Double-click sidebar | buka/fokus | tab baru | **tab baru (cara Postman)**. Bukan rename — rename hanya menu konteks / shortcut rename |
| Always open in new tab | — | setting | setting Settings → General, default mati |
| Tutup tab aktif | tab tetangga aktif | sama | tab kanan menjadi aktif; di ujung kanan, tab kiri |
| Tutup tab nonaktif | aktif tidak berubah | sama | aktif tidak berubah |
| Tutup tab terakhir | tab kosong/start | sama | kembali ke Start (satu tab pristine tersembunyi) |
| Tutup tab dirty | prompt/auto-save | prompt Save | prompt Save / Don't Save / Cancel |
| Close others/right/left/all/saved | ada semua | others/all | ada semua; pinned bertahan kecuali Close All/Saved* |
| Batch close dengan tab dirty | auto-save dulu | prompt | prompt **berurutan per tab dirty** (tidak ada yang dibuang diam-diam, tidak auto-save diam-diam) |
| Pinned | — (browser-style) | — | pin mengelompok di kiri; duplicate tab pinned menjadi draft tak-terpin **setelah** blok pinned |
| Duplicate tab | Clone Tab | Duplicate | draft baru tanpa `saved_as` (simpan bertanya tempat), aktif |
| Reopen closed | — | recently closed dropdown | `Ctrl+Shift+T` + daftar recently closed di menu overflow; membuka yang sudah terbuka lagi = fokus, bukan duplikat identitas |
| Drag reorder tab | ada | ada | Move left/right di menu konteks + overflow (drag strip belum; lihat §5) |
| Tab overflow | scroll | scroll + menu | strip scroll horizontal, fade tepi, menu chevron berisi semua tab + recently closed + aksi tab aktif |
| Menu konteks tab (klik kanan tab) | ada | ada | ada: pin, duplicate, move, close, close others/left/right/all/saved, reopen, new tab |
| `Ctrl+T` / `Ctrl+W` | ada | ada | ada (rebindable di Settings → Shortcuts) |
| Session restore | tab dipulihkan | tab dipulihkan | tab + urutan + pinned + tab aktif dipulihkan; recently-closed tidak dipulihkan |
| Contoh (example) | tab read-only sendiri | — | sama; klik lagi fokus, tutup lalu klik buka lagi |
| Halaman khusus saat buka tab | disembunyikan | — | editor environment tertutup saat navigasi ke request |
| Tutup/buka pane | drag divider mentok | drag divider + ikon layout | **drag divider mentok**; ikon layout split di title bar hanya mengganti orientasi. **Tidak ada ikon mata pane di mana pun** (mata hanya untuk show/hide password) |

\* Close All dan Close Saved menutup juga tab pinned yang bersih
(sesuai nama aksinya di Bruno); tab dirty tetap lewat prompt berurutan.
Close Others/Left/Right tidak menyentuh pinned.

## 3. Akar bug "tab ditutup tidak bisa dibuka lagi"

Dua penyebab yang saling menguatkan, keduanya diperbaiki:

1. **Double-click sidebar memulai rename, dan rename tidak pernah
   selesai saat pengguna klik di tempat lain.** Klik request (tab
   terbuka) lalu klik lagi cepat — atau double-click seperti kebiasaan
   Postman — mengubah baris menjadi field rename. Menutup tab tidak
   mengakhiri rename, jadi baris selamanya berupa text input: klik
   berikutnya masuk ke input, bukan membuka tab. Perbaikan:
   double-click membuka tab baru seperti Postman (bukan rename), dan
   rename yang sedang berjalan **selesai (tersimpan)** saat
   pengguna menekan baris lain, menavigasi tab, atau membuka menu
   konteks — seperti blur di Bruno/VS Code. Esc tetap membatalkan.
2. **Bentuk widget baris sidebar berubah mengikuti keadaan**
   (hover ↔ stack+popover saat terpilih/menu terbuka, dan baris polos
   saat drag). Di iced, pergantian tipe widget di slot yang sama
   membuang state gesture `DragRow` (`press_origin`), sehingga release
   bisa hilang dan klik tidak pernah sampai ke handler. Perbaikan:
   baris selalu berbentuk sama — `popover(hover(base, actions), panel)`
   — terpilih, menu terbuka, maupun sedang drag. Ambang drag juga
   dinaikkan 4px → 8px agar jitter klik tidak berubah jadi drag yang
   membatalkan klik.

Tes regresi di level pesan mengunci urutan persis laporan Tuan:
`ItemPressed` + `ItemDragEnd` (buka) → `CloseTab` → `ItemPressed` +
`ItemDragEnd` lagi harus membuka tab yang sama, termasuk klik cepat
berurutan dan sesudah rename dimulai dari menu.

## 4. Aturan identitas tab

- Tab request terikat ke `(collection_id, request_id)` — bukan id saja.
  Dua collection boleh punya request ber-id sama; klik membuka yang
  benar, dan fokus tidak melompat ke collection lain.
- Open in New Tab / `Ctrl+Shift+click` membuat tab kedua dengan
  `saved_as` yang sama (seperti Postman). Klik sidebar biasa
  memfokuskan tab pertama yang cocok.
- Duplicate membuat draft **tanpa** `saved_as`: menyimpan kopinya
  bertanya tempat dan tidak pernah menimpa file aslinya diam-diam.
- Reopen closed: bila request-nya sudah terbuka lagi lewat sidebar,
  reopen memfokuskan tab itu dan membuang snapshot lama, bukan membuat
  tab kedua beridentitas sama. Snapshot pinned kembali ke blok pinned.
- Pinned selalu blok kiri yang rapat: pin/unpin/duplicate/reopen tidak
  pernah menyisipkan tab tak-terpin di tengah blok pinned.

## 5. Batas yang diakui

- Drag reorder tab di strip belum ada; reorder lewat Move left/right
  (menu konteks klik kanan tab dan menu overflow), yang menghormati
  blok pinned.
- Preview tab Postman sengaja tidak diadopsi (lihat §2).
- Force Close Postman tidak diadopsi: prompt dirty Nyawit sudah
  menyediakan Don't Save, dan batch close tidak pernah membuang edit
  tanpa prompt.
