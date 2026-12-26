# Nyawit API licence

Nyawit API is a fork of [Rustman](https://github.com/rust-man-org/rustman)
by Animesh Chaudhri. Its licence combines two parts, and both are kept
as they are:

| Part | Licence | Full text |
| --- | --- | --- |
| Upstream Rustman heritage | MIT | [`LICENSE-MIT`](../LICENSE-MIT) |
| Nyawit Dev contributions (new code and changes for Nyawit API) | GPL-3.0-or-later | [`LICENSE-GPL-3.0-or-later`](../LICENSE-GPL-3.0-or-later) |
| [nyawit-editor-components](https://github.com/nyawit-dev/nyawit-editor-components), the editor and component library the app links | GPL-3.0-or-later | in that library's repository |

The combined summary is in [`LICENSE`](../LICENSE) at the repository
root, with the SPDX identifier `GPL-3.0-or-later AND MIT`. The Cargo
metadata (`license` in the root and workspace `Cargo.toml`) uses the
same identifier.

## What it means for distribution

Because the Nyawit Dev contributions and the editor library are
GPL-3.0-or-later, distributing Nyawit API as a whole — including the
combined release binaries (.deb, Windows installer, .dmg, tar/zip
archives, and `nyawit-cli`) — follows the GPL-3.0-or-later obligations:

- recipients are entitled to the corresponding source, which is
  available in this repository;
- recipients may copy, modify, and redistribute under that GPL's
  terms, including the obligation to pass the same licence on to
  derivative works;
- the upstream copyright notice and MIT text in `LICENSE-MIT` remain
  in force for the Rustman heritage and must be preserved.

All three licence texts ship inside every release package: in
`/usr/share/doc/nyawit/` in the .deb, beside `nyawit.exe` in the
Windows installer and zip, in `Contents/Resources/` in the macOS
bundle and beside the app in the .dmg, and inside the Linux/macOS tar
archives.

## Contributions

Contributions that land in this repository are accepted under
GPL-3.0-or-later, the same as other Nyawit Dev contributions. Parts
that come from upstream Rustman do not change licence to GPL; they
stay MIT, and their upstream notices are not removed.

This document is a summary for readers, not legal advice. Where they
differ, the texts in `LICENSE-MIT` and `LICENSE-GPL-3.0-or-later`
govern.

## Provenance and SPDX

The project's combined SPDX identifier is `GPL-3.0-or-later AND MIT`
(Cargo metadata and `SPDX-License-Identifier` headers on files touched
by the security hardening). The MIT part is the Rustman heritage by
Animesh Chaudhri; Nyawit Dev contributions are GPL-3.0-or-later.
Third-party notices (Lucide/Feather icons, embedded fonts) live in
[`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md) and ship in every
release package together with `FONT-LICENSES`. A full per-line
provenance audit (SPDX headers on every file) has not been done; do
not claim it is mechanical until those headers are complete.
