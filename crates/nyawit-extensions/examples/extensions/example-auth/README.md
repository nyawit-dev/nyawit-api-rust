# Example Auth

Contoh ekstensi `auth` Nyawit: guest core-WASM (tanpa WASI) yang menambah
header `X-Nyawit-Signature` (hash FNV-1a dari `method + "\n" + url`) dan,
bila variabel non-secret `key_id` tersedia lewat import `env.get_variable`,
header `X-Nyawit-Key-Id`. Header request yang sudah ada dipertahankan.

Kontrak guest lengkap ada di `src/host.rs` crate `nyawit-extensions` dan di
`wit/since_v0.1.0/nyawit.wit`.

## Build

```sh
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/example_auth.wasm .
```

`example_auth.wasm` hasil build disertakan di folder ini dan dipakai tes
crate `nyawit-extensions` (`tests/extensions.rs`) sebagai guest sungguhan;
bangun ulang dan salin lagi bila `src/lib.rs` berubah.

## Izin dan secret

Manifest (`extension.toml`) menyatakan `id = "nyawit.example-auth"`,
`kind = "auth"`, `author`, `license = "MIT"` (file `LICENSE` disertakan),
`entry = "example_auth.wasm"`, dan izin `auth.sign` + `variables.read`.
Host hanya memuat guest ini bila user menyetujui (grant) kedua izin itu.

Request yang dilihat guest sudah ter-redaksi: nilai header kredensial
(`Authorization`, `Cookie`, dll.), parameter query mirip token, password
userinfo URL, dan setiap kemunculan nilai secret diganti placeholder
`{{redacted}}`. Tanda tangan dihitung dari method dan URL ter-redaksi itu.
Variabel secret tidak pernah bisa dibaca lewat `env.get_variable`.
