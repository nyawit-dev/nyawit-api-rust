# Example Auth

Example Nyawit `auth` extension: a core-WASM guest (no WASI) that adds an
`X-Nyawit-Signature` header (an FNV-1a hash of `method + "\n" + url`) and,
when the non-secret `key_id` variable is available through the
`env.get_variable` import, an `X-Nyawit-Key-Id` header. Existing request
headers are preserved.

The full guest contract is in `src/host.rs` of the `nyawit-extensions`
crate and in `wit/since_v0.1.0/nyawit.wit`.

## Build

```sh
rustup target add wasm32-unknown-unknown
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/example_auth.wasm .
```

The built `example_auth.wasm` is included in this folder and used by the
`nyawit-extensions` crate tests (`tests/extensions.rs`) as a real guest;
rebuild and copy it again whenever `src/lib.rs` changes.

## Permissions and secrets

The manifest (`extension.toml`) declares `id = "nyawit.example-auth"`,
`kind = "auth"`, `author`, `license = "MIT"` (the `LICENSE` file is
included), `entry = "example_auth.wasm"`, and the `auth.sign` +
`variables.read` permissions. The host only loads this guest when the
user grants both of those permissions.

The request the guest sees is already redacted: credential header values
(`Authorization`, `Cookie`, etc.), token-like query parameters, the URL
userinfo password, and every occurrence of a secret value are replaced
with the `{{redacted}}` placeholder. The signature is computed from the
method and that redacted URL. Secret variables can never be read through
`env.get_variable`.
