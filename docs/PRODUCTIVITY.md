# Chain, favorit/pin/tag, bulk edit, dan faker

Panel **Chain** di header Collections membuka empat tab dalam satu dialog.

## Request: favorit, pin, filter tag

- Cari berdasarkan nama, URL, atau tag; filter satu tag lewat chip atau
  kolom tag; batasi ke favorit saja dan/atau pin saja.
- Request ter-pin tampil paling atas, lalu favorit, lalu urutan nama.
- Favorit, pin, dan chain adalah data lokal sesi aplikasi. Keduanya tidak
  ditulis ke file collection Bruno/OpenCollection, jadi interoperabilitas
  file tidak berubah dan tidak ada field khusus Nyawit di project.
- Centang request untuk bulk edit atau menambahkan beberapa request ke
  chain sekaligus (urutan mengikuti daftar terfilter).

## Chain: request chaining visual

1. Tambahkan request dari tab Request (`+ Chain` atau terpilih sekaligus).
2. Urutkan dengan tombol ↑/↓, aktif/nonaktifkan per langkah.
3. Isi ekstraksi opsional per langkah: nama variabel dan sumbernya —
   JSON path (`$.data.token`, `$.items[0].id`), `header:X-Request-Id`,
   atau `$status`.
4. Jalankan. Langkah berjalan berurutan; nilai terekstrak tersedia sebagai
   `{{variabel}}` di langkah berikutnya dan menimpa environment. Setiap
   langkah tetap memakai environment ter-scope collection-nya serta
   script global/request seperti send biasa.
5. Ekstraksi yang tidak ditemukan atau error transport menghentikan
   chain. Hasil per langkah ditampilkan; nilai variabel rahasia
   (token/password/secret/dll.) ditampilkan termasking, nilai aslinya
   tetap mengalir ke langkah berikutnya.

Batas: satu chain aktif per sesi (belum ada banyak chain bernama), dan
JSON path yang didukung adalah subset `$.a.b[0].c` — bukan JSONPath
penuh (filter/wildcard).

## Bulk edit request

Untuk request terpilih, dalam satu penerapan:

- tambah/hapus tag (pisahkan koma),
- upsert header (case-insensitive) dan/atau hapus header,
- ganti teks URL secara literal (mis. host lama → host baru),
- ganti method (kosong = tetap).

Field kosong tidak mengubah apa pun dan menerapkan edit yang sama dua
kali tidak menggandakan tag/header. Perubahan disimpan ke store dan
file folder collection. Tab terbuka yang bersih mengikuti hasil; tab
dengan edit belum tersimpan tetap kotor dan tidak ditimpa.

## Variabel dinamis dan faker

Token digenerate segar di setiap referensi dan menang atas environment
bernama sama, di URL, params, header, auth, body, form, dan GraphQL.
Selain `$guid`, `$uuid`, `$timestamp`, `$timestampMs`, `$randomInt`, dan
`$randomString`, tersedia `$isoTimestamp`, `$randomBoolean`,
`$randomFirstName`, `$randomLastName`, `$randomFullName`, `$randomEmail`,
`$randomUserName`, `$randomPhoneNumber`, `$randomCity`, `$randomCountry`,
`$randomCompanyName`, `$randomJobTitle`, `$randomWord`,
`$randomLoremSentence`, `$randomIP`, `$randomUrl`, `$randomColor`,
`$randomPrice`, `$randomDate`, `$randomHex`, serta alias `$faker.name`,
`$faker.email`, `$faker.phone`, `$faker.city`, `$faker.company`,
`$faker.word`, dan `$faker.sentence`. Data contohnya bernuansa Indonesia
dan email selalu `@example.com`. Tab Faker menampilkan preview dan
menyisipkan token ke URL tab aktif.
