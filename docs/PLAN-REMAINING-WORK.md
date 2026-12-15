# Rencana kerja sisa — Nyawit API

> **Catatan:** tabel inventaris di bawah adalah snapshot verifikasi per
> commit `9709fe0`; log progres di bagian bawah dokumen ini yang lebih
> baru dan yang berlaku. Sejak snapshot itu, batch-batch berikutnya
> menyelesaikan sebagian besar item Fase 1–5, dan Flows, mock server,
> serta import/export Bruno `.bru` kemudian **dihapus dari kode**
> (lihat "Unreleased changes" di `readme.md`).

Disusun 2026-12-15 dari review terverifikasi terhadap kode (commit `9709fe0`).
Dokumen ini melengkapi `PLAN-IMPROVEMENT.md` dan `PLAN-BRUNO-RUSTMAN.md`
untuk semua item yang **belum selesai / baru sebagian**. Status di bawah
bukan dugaan: diverifikasi dengan grep/read pada source, bukan dari teks dokumen.

## Aturan main

- Branch `development` saja. **Tidak ada release / tag tanpa perintah owner.**
- Tiap batch: implement → verifikasi (`cargo fmt --check`, `cargo clippy`,
  `cargo test`, `cargo check`) → push `development` → laporan
  `dikerjakan / kendala / next`.
- Visual quality hanya diklaim dari screenshot owner.
- Eksekusi memakai **multi-agen**. Paralel hanya untuk file yang **tidak saling
  overlap**. File bersama (`src/message.rs`, `src/app/boot.rs`,
  `src/app/update/workspaces.rs`, `Cargo.toml`, workflow release) dikerjakan
  **serial**, satu agen per cluster.
- Agen dilarang `git commit` / `push`, dilarang `cargo fmt / build / test`.
  Verifikasi terpusat dilakukan orkestrator setelah semua agen selesai.

## Legenda

✅ selesai · ⚠️ sebagian · ❌ belum ada

## Inventaris status terverifikasi

| Item | Status | Bukti singkat |
|---|---|---|
| Multiple workspaces (BRM P1) | ✅ | `nyawit-store/src/workspaces.rs`, `app/update/workspaces.rs` |
| File workspace YAML v1 (BRM P2) | ✅ | `file_workspace.rs`, `WORKSPACE-FORMAT.md` |
| Bruno/Postman bridge (BRM P4) | ✅ | `formats/src/import/{bruno,postman}.rs` |
| Index/FTS/library (BRM P3) | ✅ | `file_workspace.rs` FTS5 + tes |
| Index/FTS dipakai app + watcher (BRM P3) | ⚠️ | API hanya dipakai di crate; boot baca SQLite; tanpa watcher live |
| In-app Git (BRM P5) | ⚠️ | Menu workspace jalan; Git panel belum ke folder workspace |
| Migrasi SQLite→YAML (BRM P6) | ⚠️ | Logika ada; tanpa tes; secret merge-back tidak lengkap |
| Bruno/Postman optimization (IMP P0) | ✅ | export UI + menu; env export standalone tanpa entry UI |
| Merge-conflict UI (IMP P1) | ✅ | `nyawit-git/src/vcs/conflicts.rs`, `dialogs/collab.rs` |
| Per-request history (IMP P1) | ⚠️ | log + restore ada; **blame tidak ada** |
| Workspace templates (IMP P1) | ✅ | `nyawit-store/src/templates.rs` |
| gRPC / SSE / OAuth2 / mTLS / mock (IMP P2) | ❌ | nol implementasi; beberapa ditolak eksplisit |
| Proxy (IMP P2) | ⚠️ | env proxy saja; tanpa PAC / UI |
| Collection runner + HTML/JUnit (IMP P2) | ⚠️ | Runner single-request; CLI text/JSON |
| Branding (IMP P3) | ✅ | atribusi upstream disengaja sesuai `REBRAND.md` |
| Theme "Hutan Malam" (IMP P3) | ❌ | tema ada tapi nama berbeda |
| Command palette (IMP P3) | ✅ | 22 command |
| Customizable shortcuts (IMP P3) | ⚠️ | daftar read-only hardcoded |
| Indonesian UI i18n (IMP P3) | ❌ | string UI hardcoded English |
| CI lintas OS (IMP P4) | ⚠️ | release 3 OS; test/lint Linux-only |
| Installer native (IMP P4) | ⚠️ | `.dmg` ada; `.deb` & Windows setup tidak ada |
| Visual regression (IMP P4) | ❌ | golden test pin format, bukan piksel |
| Benchmark 10k (IMP P4) | ⚠️ | infra ada tapi 2.000 request |
| Docs Bahasa Indonesia (IMP P4) | ❌ | `lang="en"` |
| CLI runner expansion (IMP P5) | ⚠️ | `--env/--var/--data-dir`; tanpa HTML/JUnit |
| Scripting plugins (IMP P5) | ❌ | tidak ada plugin system |
| Insomnia / OpenAPI export / AsyncAPI (IMP P5) | ⚠️ | hanya OpenAPI import |
| Flows (DEV roadmap 1) | ❌ | tidak ada tipe Flow |
| Git story (DEV roadmap 2) | ⚠️ | conflict UI ✅; commit-on-save & secret query ❌ |
| Import/export lanjutan (DEV roadmap 3) | ⚠️ | HAR, OpenAPI security→auth ❌ |
| Variable scopes (DEV roadmap 4) | ❌ | hanya satu scope |
| Per-request timeout (DEV roadmap 5) | ❌ | global only |
| Scripting engine growth (DEV roadmap 6) | ❌ | loop/regex/arithmetic/hash-HMAC ❌ |
| Rough edges DEV (4 item) | ⚠️ | masih semuanya benar |

---

## Fase 0 — Konsolidasi dokumentasi (paralel, docs-only)

- [ ] Perbarui `docs/DEVELOPMENT.md`:
  - koreksi Postman: scripts & collection variables **benar-benar di-import**,
    scripts **benar-benar di-export**;
  - tambahkan subsystem file-workspace + Bruno bridge ke tabel workspace
    layout, arsitektur, dan feature status;
  - roadmap "Finish git story": conflict handling sudah ada UI, `.gitignore`,
    one-file-per-request dan `sort_order` sudah ada di `file_workspace.rs`;
  - tambahkan pointer ke dokumen ini.
- [x] `docs/PLAN-REMAINING-WORK.md` (dokumen ini).

## Fase 1 — Quick wins (paralel, file ownership disjoint)

| Task | File ownership | Agen |
|---|---|---|
| Theme **Hutan Malam** (palet hutan malam: hijau/teal gelap, kontras sesuai theme lain) | `src/ui/theme.rs` saja | A1 |
| Benchmark **10k request** (tambah `bench_10k` ignored / env scale; jangan ubah test lain) | `src/app/boot/bench.rs` saja | A2 |
| CLI report **HTML + JUnit XML** (`--html`, `--junit`; escaping manual, tanpa dep baru) | `crates/nyawit-cli/*` saja | A3 |
| CI test/lint **macOS + Windows** (release.yml tidak disentuh) | `.github/workflows/ci-iced.yml` saja | A4 |
| Installer **`.deb` + Windows setup** (tanpa trigger release) | `packaging/*`, `.github/workflows/release.yml` | A5 |
| Koreksi dokumen (Fase 0) | `docs/DEVELOPMENT.md` saja | A6 |

## Fase 2 — Lengkapi subsystem yang sudah ~90% (serial, file bersama)

Urutan wajib karena menyentuh `message.rs` / `boot.rs` / `workspaces.rs`:

1. **Per-request blame** — `crates/nyawit-git/src/vcs/blame.rs` (baru) +
   `vcs/mod.rs`, `src/message.rs`, `src/app/update/workspaces.rs`,
   `src/ui/layout/dialogs/collab.rs`, `src/ui/sidebar/collections/menu.rs`.
2. **Live watcher + pakai index/FTS di app** — `subscription.rs`, `boot.rs`,
   `app/update/palette.rs`, `file_workspace.rs`. Ganti `load_all()` saat
   listing/search dengan `entries()/search()/load_request()`.
3. **Git panel terintegrasi ke folder workspace** — `app/update/git/*`,
   `ui/sidebar/git/*`, `app/update/workspaces.rs`. Hilangkan reset
   `git_active_repo = LOCAL_ID` saat switch.
4. **Tes migrasi + seragamkan secret merge-back** — `src/app/boot.rs`,
   samakan dengan `vcs::keep_local_secrets` (cookie rows, credential header
   rows, URL password, source headers).
5. **Per-request timeout** — `nyawit-core/src/domain/request.rs`,
   `src/state/tabs.rs`, `src/message.rs`, `request_ops.rs`, UI settings.
6. **Commit-on-save (opsi) + secret di query params** — `app/session.rs`,
   `app/update/request.rs`, `nyawit-core/src/secrets.rs`.

## Fase 3 — Editor & UI (serial, file bersama)

1. **Customizable shortcuts** — `ui/settings/shortcuts.rs`, state binding,
   `src/message.rs`, `app/update/settings.rs`, `ui/layout/mod.rs`.
2. **Full Indonesian UI (i18n)** — tambah dep `rust-i18n`, `locales/id-ID`,
   default locale, `tr!`/`fl!` untuk seluruh string UI. Paling banyak menyentuh
   file → lakukan terakhir di fase ini.

## Fase 4 — Protocol & runner (serial, `Cargo.toml` bersama)

1. SSE client (`text/event-stream` parser).
2. OAuth2 authorization code + PKCE + token store (tambah `AuthType`).
3. mTLS client certificate + custom CA (`TlsOptions`).
4. Proxy PAC/WPAD + UI proxy per-request.
5. gRPC (proto + reflection, unary/streaming) — paling berat.
6. In-app collection runner — pakai ulang report HTML/JUnit dari Fase 1.
7. Mock server.

## Fase 5 — Ecosystem & quality

1. Insomnia import.
2. OpenAPI export (round-trip).
3. AsyncAPI import.
4. Flows (domain + runner + panel; browser capture terpisah, unscoped).
5. Variable scopes (collection/global, `$guid`/`$timestamp`, recursive).
6. Scripting engine growth (loop, regex, arithmetic, hash/HMAC) — butuh tag
   baru `rustman-engine`.
7. Scripting plugins.
8. Visual regression tests.
9. Docs site Bahasa Indonesia.

## Fase 6 — Hardening & release prep

1. App package masuk `[workspace.lints]` (CLI/fmt/clippy green 3 OS).
2. Defer startup work (4 rough edges DEV).
3. Final QA lintas OS.
4. **Menunggu perintah owner untuk release/tag.**

---

## Strategi multi-agen

- **Paralel:** Fase 0 & Fase 1 — tiap agen hanya menyentuh file di kolom
  `File ownership`. Agen dilarang menyentuh file agen lain.
- **Serial:** Fase 2 ke atas — karena `src/message.rs`, `src/app/boot.rs`,
  `src/app/update/workspaces.rs`, dan `Cargo.toml` adalah file bersama.
- Agen **tidak** commit/push, **tidak** menjalankan `cargo fmt/build/test`.
  Setiap agen mengembalikan: file yang diubah, symbol baru, follow-up lintas
  file (kalau ada), dan risiko.
- Orkestrator: gabungkan hasil → `cargo fmt --check` → `cargo clippy` →
  `cargo test --workspace --all-targets` (dua feature set) → push `development`
  → laporan ke owner.
- Worktree per agen dipakai hanya jika terjadi konflik file bersama.

## Log progres

- 2026-12-15 (batch 1): Fase 0 selesai (koreksi `DEVELOPMENT.md`). Fase 1
  selesai: theme Hutan Malam, benchmark 10k, CLI HTML/JUnit (+ e2e test),
  CI test/lint 3 OS, installer `.deb` + Windows setup.
- 2026-12-15 (batch 2): Fase 2.1 blame selesai; 2.3 panel Git ↔ folder
  workspace selesai (pseudo-repo `WORKSPACE_ID`; switch/restore sengaja
  ditolak di mode workspace); 2.4 tes migrasi + secret merge-back selesai;
  2.5 per-request timeout selesai. 2.2 watcher/FTS, 2.6 commit-on-save +
  secret query params belum.
- 2026-12-15 (batch 3): Fase 4.1 SSE parser (`nyawit-http/src/sse.rs`) dan
  4.3 mTLS + custom CA selesai. Fase 5.1–5.3 (Insomnia import, OpenAPI
  export round-trip, AsyncAPI import) selesai dan terdaftar di registry.
- 2026-12-15 (batch 4): Fase 2.2 live watcher selesai (poll hash 2s, tunda
  saat dialog/konflik/dirty-tab, reload via lepas lock — sekaligus memakai
  pola yang sama untuk memperbaiki reload pull yang sebelumnya no-op);
  2.6 commit-on-save + strip secret query params/URL selesai (field
  `commit_on_save` proper di AppState); 4.2 OAuth2 selesai (domain `oauth2`
  + PKCE + token store + browser flow inti di crates; tab menyimpan field
  OAuth2 dan auth panel mengeditnya, tombol "Get token" browser-flow di UI
  masih follow-up). Ekspor OAuth2: Postman `oauth2`, Bruno/OpenCollection
  bearer, OpenAPI `oauth2` authorizationCode flow.
- 2026-12-15 (batch C): UI browser-flow OAuth2 selesai (tombol Get token,
  guard in-flight; refresh-token storage masih follow-up). PAC selesai:
  subset evaluator deterministik di `services/pac.rs` (bukan JS engine),
  fetch per-send, client proxy per-send via `nyawit-http`
  `build_client_with_proxy` baru; `pac_url` field AppState proper.
  Customizable shortcuts selesai untuk subset 4 aksi di
  `app_shortcuts` (focus URL, command palette, save, next tab) via field
  chord editable + persist session; capture tekan-tombol dan rebind aksi
  subscription masih follow-up.
- 2026-12-15 (batch D): in-app collection runner selesai (dialog + export
  HTML/JUnit; status di thread-local slot — pindah ke AppState field =
  follow-up); gRPC selesai untuk reflection + unary dynamic (tonic 0.13/
  prost-reflect; streaming/UI follow-up); mock server engine selesai
  (tanpa UI); dynamic template values (`{{$guid}}`, `{{$timestamp}}`,
  `{{$randomInt}}`, `{{$randomString}}`) + resolusi rekursif (batas 10,
  siklus = literal) + `unresolved_tokens` selesai.
- 2026-12-15 (batch E): Flows v1 selesai (domain + migrasi v5 flows +
  Change::PutFlow/DeleteFlow + eksekusi extract-and-bind + UI sidebar/dialog
  minimal; flows belum masuk file-workspace YAML/git dan belum dimuat saat
  boot — follow-up tercatat di laporan E1). Variable scopes selesai
  (collection variables + global env konvensi id `"global"` + merge
  global<collection<active; kolom DB `variables` migrasi v6; seeding env
  global otomatis belum — follow-up). i18n infra selesai (rust-i18n 3.1.5,
  locale en/id untuk subset Settings/sidebar/Send; sisa UI hardcoded EN).
  Docs Indonesia subset selesai (`docs/index.id.html`).
- 2026-12-15 (batch F): runner dialog state pindah ke `AppState.runner_dialog`
  (+ `modal_open`); OAuth2 refresh-token storage + auto-renew dua-fase saat
  send selesai (merge-back di boot.rs + vcs secrets termasuk); i18n
  diperluas ke 138 kunci (seluruh halaman Settings, title/tab bar, dialog
  umum, Cancel/Connect url_bar — format placeholder rumit tetap EN);
  visual regression harness selesai (ignored test + bless mode, tanpa
  baseline ter-commit — bless pertama di mesin CI adalah follow-up).
- 2026-12-15 (batch G+H): HAR import/export; OpenAPI security→auth;
  SSE streaming UI (skema `sse://`); adopsi `[workspace.lints]` untuk app
  (crate-level allow ter-scope untuk `unreachable_pub`/lint struktural,
  sisanya diperbaiki — clippy app+libs `-D warnings` hijau di toolchain
  lokal). **Project folder**: `import_project`/`export_project` di
  formats (deteksi Nyawit native/Bruno/OpenCollection, ekspor manifest +
  requests JSON + pohon YAML + environments yml/toml + README) dan UI
  Open/Export di app; terverifikasi terhadap folder referensi nyata
  (import ≥30 request + round-trip). Warning sweep + unit test menyeluruh
  menyusul sebagai langkah penutup setelah semua feature rampung.
- 2026-12-15 (batch I): Flows termuat saat boot + file-workspace YAML
  (`flows/*.nyawit.yaml`, `ExtractSource` kini string `body:`/`header:`/
  `status` dengan fallback baca bentuk lama); env global ter-seed otomatis
  saat boot writable + editor collection variables di panel Environments;
  i18n diperluas ke 218 kunci (panel request/response, menu sidebar,
  command palette). **Engine di-fork** ke `nyawit-dev/nyawit-engine`
  (rebrand dari rustman-engine, upstream tetap remote `upstream`), custom
  v0.2.0: operator `*`/`/`/`%`, builtins sha256/HMAC, regex, `json_get`,
  `len`/`join`/`first`/`last`, string helpers, `now_ms`/`now_s` — repo ini
  kini depend ke fork tersebut (tag `v0.2.0`); clone lokal untuk
  pengembangan ada di `../rust-man-org/nyawit-engine`.
- 2026-12-15 (batch J): panel gRPC (discover + unary call, skema
  `grpc://`), UI mock server (rule drafts runtime-only, start/stop,
  reset saat switch), i18n diperluas ke 324 kunci (panel request/response,
  menu sidebar, dialogs, palette). App kini di `[workspace.lints]` penuh:
  clippy `-D warnings` hijau untuk app + semua library crates.
- Verifikasi batch 1–3: `cargo check --workspace --all-targets` hijau;
  `cargo test --workspace --exclude nyawit` hijau (crate app tidak bisa
  di-link dengan toolchain GNU lokal: `iced_aw` export ordinal — CI 3 OS
  yang menjalankan test app). Clippy 1.100 menemukan hanya warning
  pre-existing di luar file batch ini; file batch sudah dibersihkan.
