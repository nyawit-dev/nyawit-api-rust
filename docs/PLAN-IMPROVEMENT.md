# Improvement plan (approved in full by owner, 2026-12-15)

All groups below are approved and worked in phases on `development`.
Each phase: implement, verify (fmt/clippy/test/check), push `development`,
report dikerjakan/kendala/next. No release without owner order. Visual
quality is only ever claimed from the owner's screenshots.

## Phase 0 — Bruno + Postman optimization (in progress)
Bruno `.bru`/`.yaml`/`.yml` fidelity, Postman import/export + environments,
clear import/export menu entries. Insomnia deferred to Phase 5.

## Phase 1 — Data & collaboration (implemented; visual check pending owner)
- Merge-conflict UI for workspace files (detect, show both sides, resolve)
- Per-request Git history (log/blame/restore for one request file)
- Workspace templates (new workspace from template)

## Phase 2 — Protocols
- gRPC (proto + reflection, unary/streaming)
- SSE client
- OAuth2 browser flow (authorization code + PKCE, token store)
- mTLS client certificates, custom CA
- Proxy incl. PAC
- In-app collection runner with HTML + JUnit reports
- Mock server

## Phase 3 — Editor & UI
- Nyawit branding (name, logo, about) everywhere
- Hutan Malam theme
- Expanded command palette
- Customizable shortcuts
- Full Indonesian UI (i18n, Indonesian default option)

## Phase 4 — Quality & distribution
- CI/CD green on Linux/macOS/Windows
- Native installers (.deb, .dmg, Windows setup)
- Visual regression tests
- Large-collection benchmark (10k requests)
- Indonesian documentation + docs site

## Phase 5 — Ecosystem
- CLI runner expansion (reports, environments, data files)
- Scripting plugins
- Insomnia, OpenAPI (round-trip), AsyncAPI import
