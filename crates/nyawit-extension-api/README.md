# `nyawit-extension-api`

Guest SDK untuk membuat ekstensi **Nyawit API** berbasis **WebAssembly Component Model** (`api-version = "0.2.0"`, target `wasm32-wasip2`), mengikuti pola ergonomis `zed_extension_api`.

## Contoh `extension.toml` (multi-kapabilitas ala Zed)

```toml
id = "dev.contoh.bundle"
name = "Contoh Bundle"
version = "0.1.0"
api-version = "0.2.0"
kind = "theme"
capabilities = ["icons", "snippets", "auth"]
description = "Satu paket berisi tema, ikon, snippet, dan signer auth."
author = "Nama Anda"
license = "MIT"
permissions = ["auth.sign", "variables.read"]
entry = "bundle.wasm"
themes = ["themes/dark.json"]
icon-themes = ["icons/pack.json"]
snippets = "snippets/api.json"
```

## Build ke `wasm32-wasip2`

```bash
rustup target add wasm32-wasip2
cargo build --release --target wasm32-wasip2
```

Kontrak WIT berada di `wit/since_v0.2.0/nyawit.wit`. Host Nyawit API (`nyawit-extensions`) memilih linker secara otomatis berdasarkan `api-version`:
- `0.1.x` → core-WASM (`wit/since_v0.1.0`)
- `0.2.x` → WebAssembly Component Model (`wit/since_v0.2.0`)
