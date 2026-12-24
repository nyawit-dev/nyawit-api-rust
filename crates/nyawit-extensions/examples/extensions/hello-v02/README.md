# Hello v0.2 (`dev.nyawit.hello-v02`)

Contoh ekstensi `api-version = "0.2.0"` (WebAssembly Component Model) memakai SDK `nyawit-extension-api`, lengkap dengan `[[commands]]` dan `[[settings]]`.

## Build & Package

```sh
cargo run -p nyawit-ext-cli -- build crates/nyawit-extensions/examples/extensions/hello-v02
cargo run -p nyawit-ext-cli -- validate crates/nyawit-extensions/examples/extensions/hello-v02
cargo run -p nyawit-ext-cli -- package crates/nyawit-extensions/examples/extensions/hello-v02
```
