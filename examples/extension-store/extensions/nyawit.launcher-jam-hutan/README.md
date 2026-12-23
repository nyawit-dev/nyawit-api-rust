# Launcher Jam Hutan

Contoh dokumentasi ekstensi launcher (draf standar
`nyawit-launcher` 0.1). Entri katalog dan paket di contoh store ini
placeholder.

![Preview placeholder Launcher Jam Hutan](assets/preview.svg)

- **Fungsi**: widget jam launcher sebagai pohon komponen deklaratif;
  launcher yang menggambarnya dengan tema launcher.
- **Kategori / aplikasi tujuan**: `widget` / `launcher`.
- **Izin**: `ui.widget` (menyumbang widget). Tanpa jaringan, tanpa
  akses daftar aplikasi.
- **Contoh pakai**: pasang, setujui izin, tambahkan widget ke layar
  utama launcher (ukuran 2x1 atau 2x2 sejak 0.2.0).
- **Versi**: 0.2.0 stabil terbaru, 0.1.0 bisa dipilih dan terpin;
  izin sama, update tidak minta persetujuan ulang.
- **Batasan**: widget tidak meluncurkan aplikasi/proses sendiri dan
  tidak polling; render mengikuti batas fuel/memori host.
- **Lisensi**: MIT. **Laporan bug**: repo pembuat dari halaman detail.
