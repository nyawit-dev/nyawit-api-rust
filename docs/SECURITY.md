# Nyawit API security

This document summarises the security boundaries the code enforces.
Indonesian version: [`KEAMANAN.md`](KEAMANAN.md). The full extension
standard is [`EXTENSION-STANDARD.md`](EXTENSION-STANDARD.md).

## WASM extensions

1. Guests run in Wasmtime without WASI: no file, socket, or process
   access except through host functions their permissions allow.
2. Every guest invocation is bounded by fuel (instructions), linear
   memory, instance/memory/table counts and table elements, a
   host-call budget (per-kind call caps, total calls, total bytes),
   and a wall-clock deadline (checked in host functions and enforced
   by epoch interruption for guests that never call the host).
3. Outbound HTTP goes through the host only: HTTPS only, the host
   must be on the user-approved allowlist, private/loopback/
   link-local/CGNAT IPs and their mapped forms are refused,
   framing/hop-by-hop headers are dropped, and header/request/
   response sizes are capped. Redirects are followed manually for at
   most 5 hops and **every hop is re-validated** against the
   allowlist; credential headers are stripped when a hop crosses
   hosts.
4. Default extensions that install and enable without a consent
   dialog are pinned in the binary: id → kind + maximum permissions.
   A default that changes kind, grows capabilities, or asks beyond
   its pin is refused on every automatic path and can only be
   installed manually through the consent dialog.
5. Extension packages unpack into staging under entry/file/total
   limits; path traversal, symlink/hardlink entries, Windows
   reserved names (`CON`, `NUL`, `COM1`, …), alternate data streams
   (`file:stream`), trailing dots/spaces, and case-insensitive
   collisions are refused.
6. An expired store catalog (`expires-at-unix` passed) is refused
   for install/update/repair/rollback. Key-revocation and version-
   yank state only move forward: a replayed old catalog cannot
   resurrect a revoked key or a yanked version.
7. Declarative plugin UiTrees are capped in nodes, depth, children
   per node, total edges, and text size; shared children (DAGs) and
   cycles are refused so rendering is linear, and action ids in host
   namespaces (`nyawit:`, `system:`, `host:`) are refused so a plugin
   panel cannot impersonate a system dialog.

## Updater

1. A release without a `SHA256SUMS` asset is never offered or
   installed; checksum verification is mandatory, not best-effort.
2. Downloads are HTTPS from known GitHub hosts only, redirects stay
   on those hosts; the token-bearing API client only talks to
   `api.github.com`.
3. Archive extraction caps decompressed size and entry count; temp
   files beside the executable use random names and are created
   exclusively (`create_new`), never following a pre-planted symlink.

## Releases and CI

1. GitHub Actions are pinned by full commit SHA.
2. Upstream sync opens a pull request; automation never pushes to
   `master` directly.
3. Release notes are mandatory per version
   (`docs/releases/v<version>.md`); `workflow_dispatch` builds are
   always prereleases and stay draft, never "latest" for the updater.
4. `THIRD_PARTY_NOTICES.md` and the embedded-font licences
   (`FONT-LICENSES`) ship in every package.
5. CI runs `cargo-audit` (RustSec) as part of the gate.

## Deliberately deferred (Tuan's decision)

- Mandatory extension signatures: the official catalog is currently
  verified by SHA-256 checksum and Ed25519 signature when present;
  making it mandatory awaits Tuan's decision. The default
  kind/permission pin above is the mitigation that holds meanwhile.
- SBOM, fuzzing, and binary code-signing: deferred, recorded here so
  they are not mistaken for existing.
- Memory optimisation: deferred; the bounds above are security
  bounds, not memory reduction.
