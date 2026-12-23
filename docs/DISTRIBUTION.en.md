# Distribution, updates, and rollback

This document describes the Nyawit API release packages as a product:
which files are published, how updates work on each installation path,
and how to return to the previous version (rollback) if a new version
causes problems. The licences for these packages are in
[LISENSI.md](LISENSI.md).

## Release packages

Every GitHub release publishes, per platform:

| Platform | File | Update path |
| --- | --- | --- |
| Linux x86_64 / arm64 | `nyawit_<version>_<amd64\|arm64>.deb` | package manager (apt/dpkg) |
| Linux x86_64 / arm64 | `nyawit-linux-<arch>.tar.gz` | in-app updater |
| Windows x86_64 / arm64 | `nyawit-<arch>-setup.exe` (NSIS, per-user) | in-app updater |
| Windows x86_64 / arm64 | `nyawit-windows-<arch>.zip` | in-app updater |
| macOS universal | `Nyawit-macos-universal.dmg` | in-app updater |
| macOS universal | `Nyawit-macos-universal.tar.gz` | in-app updater |
| All platforms | `nyawit-cli-<arch>-<os>` (CLI archive) | re-download |
| All platforms | `SHA256SUMS` | — |

All packages contain the licence texts (`LICENSE`, `LICENSE-MIT`,
`LICENSE-GPL-3.0-or-later`). The .deb package places them in
`/usr/share/doc/nyawit/` together with a `copyright` file; the Windows
installer shows a licence summary before installation and installs all
three files next to `nyawit.exe`; the macOS bundle places them in
`Contents/Resources/` and the .dmg also includes them next to the
application.

### .deb (Linux, package manager)

- Built from the `--no-default-features` binary: the in-app updater is
  not compiled in, because `/usr/bin/nyawit` is owned by the package
  manager and only the package manager may change it. Settings → About
  on this build states that updates are managed by the package manager,
  rather than showing a non-functional updater card.
- `Depends` declares the runtime libraries the binary needs
  (xkbcommon, X11/xcb, dbus, libc), `Recommends` covers Vulkan/GL.
- The desktop entry and hicolor icons are installed in the standard
  locations; the desktop/icon caches are refreshed after installation
  and removal when the utilities are available.

### Windows installer (NSIS)

- Per-user, with no admin prompt, to
  `%LOCALAPPDATA%\Programs\Nyawit API`, with a Start Menu shortcut and
  a complete Add/Remove Programs entry (icon, location, links,
  NoModify / NoRepair).
- The licence page is shown before installation; the licence files are
  installed next to the binary. Uninstalling removes the binary, the
  licence files, the updater's rollback copy (`nyawit-previous.exe`),
  and the updater's temporary files.
- Close Nyawit API before installing a new version over an old
  installation; Windows does not allow overwriting a running
  executable.

### .dmg (macOS)

- Contains a universal `Nyawit.app` (Apple Silicon + Intel), an
  Applications link, and the licence files. The bundle is built by
  `packaging/macos/build-app.sh`: `Info.plist` contains the identifier
  `io.github.nyawit-dev.nyawit`, a numeric `CFBundleVersion` (suffixes
  such as `-nyawit.1` appear only in the display version), the
  developer-tools category, and a combined GPL/MIT copyright notice.
- This build is not yet Apple-signed/notarized (code signing is
  deferred); Gatekeeper may ask for confirmation the first time it is
  opened.

## In-app updates

The default builds (tar, zip, setup.exe, .dmg) include the updater:
Settings → About → Updates checks for the latest GitHub release. Its
guarantees:

- only a release newer than the running version is offered and
  installed; the same or an older version is rejected before any
  download;
- downloads come only from GitHub hosts over HTTPS, are size-limited,
  and are verified against the release's `SHA256SUMS` when present; a
  checksum mismatch rejects the installation;
- the extracted binary's header (ELF/Mach-O/PE) is verified before it
  replaces the running binary;
- checking when the application opens is opt-in (Settings → About →
  Check on launch); off means no network access at startup.

### Fallback if the updater fails

The updater is never the only way:

- A failed check (network, unreachable release) does not disturb the
  application: the failure is recorded and shown in Settings → About,
  and the running binary is not touched.
- A download whose checksum does not match, whose binary header is not
  recognised, or whose rollback copy cannot be written cancels the
  installation before the binary is replaced — the running version
  stays intact.
- A manual fallback is always available: download the package of the
  desired version from the GitHub releases page and install it over
  the current installation (tar/zip archive, `setup.exe`, `.dmg`, or
  `.deb`). Those packages are the same product the updater installs.
- The .deb build has no updater at all; its fallback is the package
  manager itself (`apt install` the desired version).

## Rollback

### Updater path (tar/zip/setup.exe/.dmg)

Before the binary is replaced, the updater copies the currently
running binary to `nyawit-previous` (Windows: `nyawit-previous.exe`) in
the same directory. One generation only: the next update replaces that
copy with the version it replaces. If the copy cannot be written, the
update is cancelled — a successful update always leaves a way back.

Returning to the previous version from the application: Settings →
About → Rollback → **Rollback now**, then restart. That button swaps
the same two files; if there is no `nyawit-previous` yet (never updated
through the updater), the row explains that and the button is disabled.
If the new version of the application cannot be opened at all, swap the
files manually:

1. Close Nyawit API.
2. In the binary's directory, swap the two files: rename `nyawit` to
   `nyawit-new`, rename `nyawit-previous` to `nyawit`, then rename
   `nyawit-new` to `nyawit-previous`. (On Windows the file names are
   `nyawit.exe` and `nyawit-previous.exe`.)
3. Run `nyawit` as usual; the previous version is the one running.
   Swapping once more brings back the newer version.

On macOS the binary is inside the bundle
(`Nyawit.app/Contents/MacOS/nyawit`, its copy
`Nyawit.app/Contents/MacOS/nyawit-previous`); the swap procedure is the
same. A simpler alternative on every platform: download the previous
version's archive from the releases page and install it over the
current installation.

Note: rollback swaps the binary only. The application's local data
(sessions, history, environment secrets) and project files are not
changed; the YAML project format does not change between versions
within one release series, but a much older version may not read newer
fields — unknown fields are ignored, not damaging the file.

### Package manager path (.deb)

Rollback means reinstalling the previous version's package:

```sh
sudo apt install ./nyawit_<previous-version>_amd64.deb
# or, if that version is still in your apt repository:
sudo apt install nyawit=<previous-version>
```

The .deb build has no updater and does not keep `nyawit-previous`; the
package manager is the only thing that changes `/usr/bin/nyawit`,
including during rollback.

## Acknowledged limits

- Windows/macOS code signing, notarization, SBOM, and fuzzing have not
  been done yet (deferred by the project owner's decision).
- The .deb `Depends` is declared manually following the release build
  libraries, not yet computed automatically with `dpkg-shlibdeps`.
- The NSIS installer and .dmg can only be built in full on
  Windows/macOS runners; on Linux what is verified is the macOS bundle
  script, the .deb structure, and the consistency of the release
  workflow.
- Updater rollback keeps one generation; jumping back two versions
  uses an old release archive.
- Old releases that did not publish `SHA256SUMS` are installed by the
  updater without checksum verification (binary header verification
  only); all current releases publish it and a mismatch rejects the
  installation.
