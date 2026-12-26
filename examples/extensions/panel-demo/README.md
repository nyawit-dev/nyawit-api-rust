# Panel Demo

Contoh ekstensi `ui` dengan empat panel bebas. Setiap `[[views]]`
di `extension.toml` memilih dock-nya lewat `location`:
`sidebar`, `panel`, `tab`, atau `dialog`. Lihat
`docs/PLUGIN-PANEL.md` untuk rancangan lengkapnya.

Guest-nya komponen WASM biasa yang mengekspor `render-view` dan
`on-ui-event` dari kontrak WIT terbuka (tanpa SDK). Host
menggambar chrome panel (judul, Refresh, Close) dan isi
deklaratif `UiTree` yang dikembalikan guest.
