# nyawit-engine

Mesin script kecil buatan Nyawit Dev untuk Nyawit API: bahasa script
sendiri (bukan JavaScript), interpreter Rust, sandbox ketat, dan batas
sumber daya yang jelas. Ditulis clean-room sebagai kontribusi Nyawit Dev
dan berlisensi **GPL-3.0-or-later** (lihat [LICENSE](LICENSE)).

Tujuannya sempit dan disengaja: script pre-request dan test di klien API —
mengambil token dari respons JSON, memeriksa status, menyimpan variabel
untuk request berikutnya — tanpa memberi script akses ke file, jaringan,
proses, atau sistem operasi.

## Memakai dari Rust

```rust
use nyawit_engine::{Engine, Error, Host, Limits, Value};

#[derive(Default)]
struct HostSaya {
    variabel: std::collections::BTreeMap<String, Value>,
    hasil_test: Vec<(String, bool)>,
    log: Vec<String>,
}

// Host satu metode: panggilan bernama yang bukan fungsi pengguna dan
// bukan builtin diteruskan apa adanya; host yang memutuskan artinya.
impl Host for HostSaya {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, Error> {
        match (name, args) {
            ("get_var", [Value::String(nama)]) => {
                Ok(self.variabel.get(nama).cloned().unwrap_or(Value::Null))
            }
            ("set_var", [Value::String(nama), nilai]) => {
                self.variabel.insert(nama.clone(), nilai.clone());
                Ok(Value::Null)
            }
            ("test", [Value::String(nama), Value::Bool(lulus)]) => {
                self.hasil_test.push((nama.clone(), *lulus));
                Ok(Value::Bool(*lulus))
            }
            ("print" | "log", args) => {
                let baris = args.iter().map(Value::display).collect::<Vec<_>>().join(" ");
                self.log.push(baris);
                Ok(Value::Null)
            }
            _ => Err(Error::host(format!("fungsi '{name}' tidak dikenal"))),
        }
    }
}

let engine = Engine::new(Limits::default());
let mut host = HostSaya::default();
let globals = vec![(
    "response".to_string(),
    Value::Map(std::collections::BTreeMap::from([
        ("status".to_string(), Value::Number(200.0)),
        ("body".to_string(), Value::String("{\"token\":\"abc\"}".into())),
    ])),
)];

let hasil = engine.run(
    r#"
    assert(response.status == 200, "status harus 200");
    let data = json_parse(response.body);
    set_var("token", data.token);
    data.token
    "#,
    globals,
    &mut host,
);
assert_eq!(hasil.unwrap(), Value::String("abc".into()));
```

Kontrak API publik:

- `Engine::new(limits: Limits) -> Engine` — satu engine boleh dipakai
  berulang; setiap `run` mulai dari keadaan bersih (variabel script tidak
  bocor antar-run; yang bertahan hanya yang disimpan lewat `Host`).
- `engine.run(source, globals, &mut host) -> Result<Value, Error>` —
  `source: &str`; `globals: Vec<(String, Value)>` adalah nama yang bisa
  dibaca script sejak baris pertama (mis. `response`); nilai kembali
  adalah nilai ekspresi terakhir atau `return` di tingkat atas, `null`
  bila tidak ada.
- `Value`: `Null`, `Bool(bool)`, `Number(f64)`, `String(String)`,
  `List(Vec<Value>)`, `Map(BTreeMap<String, Value>)` — urutan kunci map
  selalu terurut, jadi keluaran JSON dan iterasi deterministik. Ada
  `From` untuk bool/angka/string/`Vec<Value>`/`BTreeMap`, serta metode
  `type_name()`, `is_truthy()`, `display()`, dan `to_json()`.
- `Host`: satu metode
  `call(&mut self, name: &str, args: &[Value]) -> Result<Value, Error>`.
  Panggilan bernama diselesaikan berurutan: fungsi pengguna, lalu
  builtin, lalu `Host::call` — termasuk nama bertitik dari rantai
  member (`obj.metode(...)` menjadi `"obj.metode"`). Closure
  `FnMut(&str, &[Value]) -> Result<Value, Error>` juga bisa langsung
  dipakai sebagai host, dan `NoHost` menolak semua panggilan bernama.
  Efek keluar script (`set_var`, `test`, `log`/`print`, …) melewati
  trait ini; engine sendiri tidak menyentuh disk, jaringan, atau
  environment proses.
- `Error`: metode `kind()` (`Lex`/`Parse`/`Runtime`/`Limit`/`Host`),
  `message()`, `line()` dan `column()` yang mengembalikan
  `Option<usize>` 1-based (`None` bila posisi tidak diketahui, mis.
  error dari host); `Display`-nya berbentuk `baris L, kolom C: pesan`.

## Bahasa

### Nilai

| Jenis | Contoh | Catatan |
|---|---|---|
| null | `null` | ketiadaan nilai; field JSON yang tidak ada membaca `null` |
| bool | `true`, `false` | |
| number | `42`, `3.14`, `-5` | satu jenis angka (f64); `1 == 1.0` |
| string | `"halo\n"` | kutip ganda; escape `\n \t \r \" \\` |
| list | `[1, "dua", true]` | literal list; indeks mulai 0 |
| map | `{ nama: "sari", "umur": 30 }` | kunci identifier atau string; tersimpan terurut |

Kebenaran (truthiness) untuk `if`, `while`, `!`, `&&`, `||`, dan
`assert`: yang salah hanya `null`, `false`, `0`, dan string kosong.
Angka selalu berhingga: literal/operasi/`num()`/`json_parse` yang
menghasilkan `inf`/`NaN` adalah error, bukan nilai. Semua nilai lain benar — termasuk list dan map kosong. Tulis
pemeriksaan eksplisit (`if token != null`) bila maksudnya memang itu.

### Variabel dan penugasan

```nyawit
let token = "abc";
token = "def";          // penugasan ke nama yang sudah ada
let total = 0;
total += 1;             // bentuk majemuk += -= *= /= %= juga ada
let belum;              // tanpa nilai awal berarti null
```

- `let` membuat nama baru di scope blok saat ini; blok `{ ... }` membuat
  scope baru dan nama di dalamnya tidak bocor keluar.
- Membaca nama yang tidak pernah dideklarasikan adalah **error**
  (dengan baris/kolom), bukan `null` — salah ketik harus ketahuan.
- Mengakses field yang tidak ada pada map menghasilkan `null` supaya
  rantai JSON aman: `data.user.profile.name` tidak meledak di tengah.
  Member/indeks pada `null` juga menghasilkan `null`. Indeks list di
  luar jangkauan adalah error (indeks negatif menghitung dari
  belakang).
- Deklarasi ulang nama yang sama di scope yang sama ditolak. Nama
  builtin, nama host yang diumumkan lewat `Host::names`, dan global
  yang disuntikkan (`request`/`response`) terpesan: tidak dapat
  dideklarasikan, dibayangi parameter/variabel `for`, atau
  ditugaskan. Pembayangan nama pengguna di scope anak tetap sah.
- Penugasan majemuk ke indeks/member (`a[f()] += 1`) mengevaluasi
  jalur target tepat sekali.

### Operator

Dari yang paling longgar: `||`, `&&`, `==` `!=`, `<` `<=` `>` `>=`,
`+` `-`, `*` `/` `%`, unary `!` dan `-`, lalu akses `.field`,
`[indeks]`, dan panggilan `fn(args)`.

- `+` pada dua angka menjumlah; bila salah satu sisi string, sisi lain
  diubah ke teks dan digabung: `"Bearer " + token`.
- `-`, `*`, `/`, `%` hanya untuk angka. Membagi atau modulo dengan nol
  dan hasil yang meluap keluar rentang berhingga adalah error runtime,
  bukan `inf`/`NaN`.
- `<` dan kawan-kawannya hanya untuk angka (dan string dengan string,
  leksikografis); membandingkan jenis lain adalah error.
- `==` membandingkan isi: list sama bila elemennya sama berurutan,
  map sama bila field-nya sama tanpa peduli urutan. Jenis berbeda
  tidak pernah sama (`1 == "1"` itu `false`).
- `&&` dan `||` short-circuit dan menghasilkan bool dari truthiness
  kedua sisi.

### Kondisi dan loop

```nyawit
if status >= 200 && status < 300 {
    print("ok");
} else if status == 404 {
    print("tidak ada");
} else {
    print("gagal");
}

let i = 0;
while i < 3 {
    print(i);
    i = i + 1;
}

for item in ["a", "b"] {
    print(item);
}
for n in range(5) {        // 0, 1, 2, 3, 4
    print(n);
}
```

`break` keluar dari loop terdekat, `continue` lanjut ke putaran
berikutnya. Syarat `if`/`while` memakai truthiness di atas; untuk
kejelasan tetap tulis perbandingan eksplisit seperti `if n != 0 { }`.

### Fungsi

```nyawit
fn luas(panjang, lebar) {
    return panjang * lebar;
}

fn faktorial(n) {
    if n <= 1 {
        return 1;
    }
    return n * faktorial(n - 1);   // rekursi boleh, dibatasi kedalaman
}

let hasil = luas(3, 4);            // 12
```

- `fn nama(parameter) { ... }` mendeklarasikan fungsi; `return nilai;`
  keluar membawa nilai, `return;` dan jatuh di akhir badan memberi `null`.
- Fungsi anonim adalah ekspresi (closure):
  `let kali_dua = fn(x) { return x * 2; };`
- Jumlah argumen harus sama dengan jumlah parameter; kalau tidak, error.
- Fungsi adalah closure leksikal: ia membaca dan bisa mengubah
  variabel dari scope tempat ia dideklarasikan, plus parameternya
  sendiri. Fungsi pengguna bukan `Value`: tidak bisa disimpan di
  list/map, dikirim ke builtin/host, atau dikembalikan dari `run`.
- `for nama in ...` mengiterasi elemen list, karakter string, atau kunci
  map (terurut).

### Komentar

```nyawit
// komentar sampai akhir baris
let x = 1;   // titik koma di akhir pernyataan boleh ada, boleh tidak
```

## Builtin

Hanya yang ada di tabel ini yang ada. Nama lain — termasuk `open`,
`read_file`, `exec`, `system`, `eval`, `import`, `require` — adalah
error "fungsi tidak dikenal". Itu disengaja: sandbox tidak punya pintu
belakang.

Urutan argumen selalu subjek dulu: `contains(teks, potongan)`,
`regex_match(teks, pola)`, `join(list, pemisah)`. Nilai diperlakukan
tidak berubah (immutable): `push` mengembalikan list baru.

**Umum dan konversi**

| Fungsi | Arti |
|---|---|
| `len(x)` | panjang string (karakter Unicode), list, atau jumlah field map |
| `type_of(x)` | `"null"`, `"bool"`, `"number"`, `"string"`, `"list"`, `"map"` |
| `str(x)` / `num(x)` / `bool(x)` | konversi ke teks / angka / kebenaran |
| `assert(kondisi)` / `assert(kondisi, pesan)` | kondisi salah = error yang menghentikan script |
| `assert_eq(a, b)` / `assert_ne(a, b)` / `assert_contains(wadah, isi)` | assertion dengan pesan yang menyebut nilai sebenarnya |

**String**

| Fungsi | Arti |
|---|---|
| `upper(s)` / `lower(s)` / `trim(s)` | ubah huruf dan pangkas spasi ujung |
| `contains(teks, potongan)`, `starts_with`, `ends_with` | pemeriksaan substring, peka huruf besar/kecil |
| `split(s)` / `split(s, pemisah)` | pecah pada spasi beruntun, atau pemisah harfiah |
| `join(list, pemisah)` | gabung elemen (diubah ke teks) dengan pemisah |
| `replace(s, dari, ke)` | ganti semua kemunculan harfiah; `dari` kosong adalah error |
| `slice(x, mulai)` / `slice(x, mulai, akhir)`, alias `substring` | potong string (per karakter) atau list; indeks negatif dari akhir, di luar jangkauan dijepit |

**List, map, angka**

| Fungsi | Arti |
|---|---|
| `keys(map)` / `values(map)` | list kunci/nilai, terurut menurut kunci |
| `push(list, item, ...)` | list **baru** dengan item ditambahkan di akhir |
| `pop(list)` | elemen terakhir; list kosong adalah error |
| `contains(list, item)` / `contains(map, kunci)` | keanggotaan / keberadaan kunci |
| `range(akhir)` / `range(mulai, akhir)` / `range(mulai, akhir, langkah)` | list angka, akhir tidak termasuk |
| `abs`, `floor`, `ceil`, `round`, `min(...)`, `max(...)` | matematika angka; `min`/`max` juga menerima satu list |

**JSON**

| Fungsi | Arti |
|---|---|
| `json_parse(teks)` | parse JSON menjadi nilai; teks bukan JSON adalah **error** |
| `json_stringify(nilai)` | nilai menjadi teks JSON (kunci terurut) |
| `json_get(nilai, "$.a.b[0]")` | telusur jalur (`a.b[0]` tanpa `$.` juga boleh; nilai boleh teks JSON); langkah yang hilang menghasilkan `null`, jalur rusak adalah error |

**Waktu, pola, encoding, crypto**

| Fungsi | Arti |
|---|---|
| `now_ms()` | waktu Unix saat ini dalam milidetik |
| `date_format(ms)` / `date_format(ms, format)` | format UTC; token `YYYY MM DD HH mm ss` |
| `regex_match(teks, pola)` / `regex_replace(teks, pola, pengganti)` / `regex_find_all(teks, pola)` | regex waktu-linear; pengganti harfiah (`$` tidak istimewa) |
| `base64_encode(s)` / `base64_decode(s)` | base64 standar; masukan rusak adalah error |
| `sha256_hex(s)` / `hmac_sha256_hex(kunci, pesan)` | hash heksadesimal huruf kecil |
| `url_encode(s)` / `url_decode(s)` | percent-encoding RFC 3986 |
| `uuid()` / `random_id()` | pengenal acak baru |

Hasil builtin dibatasi ukurannya (string maks. 1 MiB, list maks.
100.000 elemen); melewatinya error jelas, bukan pemotongan diam-diam.

**Host-mediasi (lapisan integrasi, bukan builtin)**

Nama-nama ini **bukan** builtin engine: interpreter meneruskannya ke
`Host::call`, dan aplikasi pemanggil yang menentukan artinya. Di
Nyawit API (`nyawit-script`) permukaannya:

| Fungsi | Arti |
|---|---|
| `test(nama, kondisi)` | catat hasil test bernama; tidak menghentikan script |
| `get_var(nama)` / `set_var(nama, nilai)` | variabel runtime antar-request; belum diatur → `null` |
| `get_env(nama)` / `set_env(nama, nilai)` | variabel environment aktif (permukaan tersendiri, bukan alias `get_var`/`set_var`) |
| `log(...)` / `print(...)` | satu baris ke tab Console |

Karena bukan builtin, `log`/`print`/`test`/`set_var` tidak tertelan
engine: efeknya selalu sampai ke host. Host lain bebas memilih nama
lain; nama yang tidak dikenal host adalah error.

Yang **tidak** ada di inti engine, dengan sengaja: baca/tulis file,
jaringan, proses/shell, environment sistem operasi, `eval`, dan impor
modul. Kemampuan seperti mengirim request hanya masuk bila host
menyediakannya (di aplikasi: `send_request`, tunduk penjaga host). Satu-satunya sumber
ketidakdeterministikan adalah `now_ms()`, `uuid()`, dan `random_id()`.
Kebutuhan khusus aplikasi — header request, cookie, JWT, AES — adalah
urusan host aplikasi di lapisan integrasi, bukan urusan engine.

## Batas sandbox (`Limits`)

Script berasal dari collection yang mungkin ditulis orang lain, jadi
setiap run dibatasi. Melewati batas adalah error runtime biasa (dengan
baris/kolom), bukan crash dan bukan hang.

| Field | Default | Arti |
|---|---|---|
| `max_steps` | 1.000.000 | langkah evaluasi (statement/ekspresi, loop dan panggilan ikut terhitung); loop tak hingga berhenti di sini |
| `timeout_ms` | 5.000 | batas waktu dinding per run; diperiksa tiap 64 langkah dan sebelum/sesudah panggilan builtin/host, dan deadline diteruskan ke host agar operasi memblokirnya menjepit diri |
| `max_memory_bytes` | 16 MiB | perkiraan kumulatif alokasi string/list/map (konservatif: yang sudah dibebaskan tetap terhitung); literal koleksi, hasil `+`, klon identifier/indeks, dan hasil builtin/host dibebankan ukuran perkiraannya, jadi penggandaan eksponensial menabrak batas ini |
| `max_call_depth` | 128 | kedalaman panggilan fungsi pengguna/rekursi |
| `max_string_len` | 1.000.000 | panjang maksimum satu string, dalam byte (juga diteruskan ke stdlib) |
| `max_collection_len` | 100.000 | elemen maksimum satu list atau map (juga diteruskan ke stdlib) |
| `max_source_bytes` | 1.000.000 | ukuran maksimum sumber script, diperiksa sebelum diurai |
| `max_value_depth` | 100 | kedalaman bersarang maksimum satu nilai list/map |

Nilai `0` pada sebuah field mematikan batas itu, kecuali
`max_call_depth` yang tetap dibatasi keras secara internal demi
melindungi stack proses host. Untuk pemakaian interaktif/tes ada
`Limits::relaxed()` yang lebih longgar tetapi tetap terbatas.
Pelanggaran batas adalah error berkategori `ErrorKind::Limit`.

```rust
let limits = Limits { max_steps: 10_000, ..Limits::default() };
let engine = Engine::new(limits);
```

## Contoh: register → login → booking

Tiga request berurutan dalam satu collection. Host aplikasi menyuntikkan
global `response` (`{ status, body }`, `body` berupa teks) ke script test
setiap request, dan variabel yang disimpan `set_var` dibaca request
berikutnya sebagai `{{token}}` dan sejenisnya.

Request 1 — `POST /auth/register`, script test:

```nyawit
assert(response.status == 201, "register harus 201");
let data = json_parse(response.body);
assert(data.id != null, "respons register harus punya id");
set_var("user_id", data.id);
test("register berhasil", data.id != null);
```

Request 2 — `POST /auth/login`, script test:

```nyawit
assert(response.status == 200, "login harus 200");
let data = json_parse(response.body);
assert(data.token != null, "respons login harus punya token");
set_var("token", data.token);
print("token tersimpan untuk booking");
```

Request 3 — `POST /booking` dengan header
`Authorization: Bearer {{token}}`, script test:

```nyawit
assert(response.status == 201, "booking harus 201");
let data = json_parse(response.body);
assert_eq(data.status, "confirmed");
set_var("booking_id", data.id);
test("booking terkonfirmasi", data.id != null);
```

Pola yang sama dipakai tes integrasi di `tests/contoh_skenario.rs`,
termasuk simulasi tiga run berurutan yang berbagi satu host.

## Error

Script berhenti pada error pertama. Error sintaks maupun runtime membawa
baris dan kolom (mulai dari 1) tempat masalahnya, misalnya:

```text
baris 2, kolom 9: nama tidak dikenal: tokne
```

Efek yang sudah terlanjur dikirim ke host sebelum error (`set_var`,
`test`, `print`) tidak ditarik kembali oleh engine; di aplikasi,
efek parsial itu tetap tercatat bersama errornya (hasil test, log,
dan variabel sebelum error tidak dibuang).

## Migrasi dari script lama

Bahasa lama (engine sebelum gelombang ini) lebih kecil: tanpa loop,
tanpa fungsi buatan sendiri, tanpa literal array/object, dan sebagian
builtin-nya terikat ke aplikasi. Yang berubah:

| Lama | Baru |
|---|---|
| `set_env("token", x)` | di aplikasi: `set_env` menulis environment, `set_var` variabel runtime — pilih yang dimaksud |
| `env("token")`, `""` bila belum diatur | `get_env("token")` / `get_var("token")`, `null` bila belum diatur; ganti cek `!= ""` menjadi `!= null` |
| `test("nama", kondisi)` | sama persis |
| `response.json()` | `json_parse(response.body)` |
| `response.text()` | `response.body` |
| `response.status` | sama persis |
| `header(...)`, `set_header(...)`, `cookie(...)`, `body()`, `set_body(...)`, `url()` | bukan builtin engine; disediakan lapisan integrasi aplikasi sebagai global/fungsi host bila aplikasi mendukungnya |
| `jwt_decode`, `aes_encrypt`/`aes_decrypt` | tidak ada di engine baru; pindah ke lapisan integrasi/host bila masih dibutuhkan |
| `sha256(s)` / `hmac_sha256(k, m)` | `sha256_hex(s)` / `hmac_sha256_hex(k, m)` (varian `_b64` lama tidak ada) |
| `regex_match(pola, teks)`, `regex_find(pola, teks)` | urutan argumen dibalik, subjek dulu: `regex_match(teks, pola)`, `regex_find_all(teks, pola)` mengembalikan list semua kecocokan |
| `json_parse` teks rusak → `null`; `base64_decode` rusak → `null` | keduanya sekarang **error**; periksa dulu atau tangani di host |
| `json_get(nilai, "a.b.0")` | tetap jalan; bentuk `$.a.b[0]` juga diterima |
| `first(list)` / `last(list)`, `join`, `len`, `upper`/`lower`/`trim`, `replace`, `contains`, `now_ms()` | `slice(list, 0, 1)`/`pop(list)` untuk first/last; sisanya sama (`replace` dengan `dari` kosong sekarang error) |
| nama tak dikenal membaca `null` | error dengan baris/kolom — perbaiki salah ketik, atau deklarasikan dulu dengan `let` |
| tanpa `*`, `/`, `%`, unary `-` | sekarang ada; `0 - 5` boleh diganti `-5` |
| tanpa loop dan fungsi | `while`, `for ... in`, `fn`, `return`, `break`, `continue` sekarang ada |
| tanpa literal list/map dan indeks `[]` | sekarang ada: `[1, 2]`, `{ a: 1 }`, `data.items[0]` |
| `json_parse("[1,2]")` untuk membuat list konstan | tetap jalan, tapi literal `[1, 2]` lebih jelas |
| error runtime tanpa posisi | error membawa baris dan kolom (`line()`/`column()`) dan kategori (`kind()`) |

Script JavaScript gaya Bruno/Postman (`bru.*`, `req.*`, `res.*`,
`pm.*`) tidak dijalankan lagi: aplikasi menolaknya dengan pesan
migrasi yang menyebut padanannya di permukaan baru.

## Lisensi

GPL-3.0-or-later. Lihat [LICENSE](LICENSE) di crate ini — berkas itu
memuat pemberitahuan lisensi dan teks lengkap GPL-3.0.
