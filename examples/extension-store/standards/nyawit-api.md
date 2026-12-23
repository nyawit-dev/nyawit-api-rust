# Standar `nyawit-api` 0.1 (ringkasan contoh)

Aplikasi tujuan: `nyawit-api`. Standar resmi dan normatifnya adalah
[`docs/EXTENSION-STANDARD.md`](../../../docs/EXTENSION-STANDARD.md);
berkas ini hanya peta ringkas untuk contoh store.

- Kategori: `theme`, `icons`, `snippets` (data), `dynamic-variable`,
  `auth`, `transform`, `importer`/`exporter`, `codegen`,
  `integration`, `ui`, `protocol`, `component` (berkode WASM).
- Izin khas: `collections.read/write`, `variables.read` (non-secret),
  `auth.sign`, `network` (daftar host disetujui user), `ui.panel`,
  `ui.component`. Matriks kind–izin mengikat (standar §4).
- Hook khas: `sign-request`, `dynamic-variable`,
  `transform-request/response`, `validate`, `import`/`export`,
  `generate`, `on-run-finished`, `render-panel`/`on-ui-event`.
- Contoh di katalog: `nyawit.example-auth` (auth, multi-versi + beta),
  `nyawit.hutan-theme` (tema data), `contoh.faker-indonesia`
  (dynamic-variable pihak ketiga, satu versi yanked),
  `nyawit.hutan-icons` (ikon multi-aplikasi).
