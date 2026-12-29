// SPDX-License-Identifier: GPL-3.0-or-later AND MIT
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::error::UpdateError;

/// Largest decompressed binary accepted from an update archive.
/// The archive download is already capped; this caps the
/// *decompression* (a small gzip/zip must not expand without bound
/// onto the user's disk next to the running executable).
pub(crate) const MAX_EXTRACTED_BYTES: u64 = 512 * 1024 * 1024;
/// Most entries scanned in an update archive before giving up.
const MAX_ARCHIVE_ENTRIES: usize = 1024;

/// An unpredictable temp path beside `exe` that does not exist yet.
/// The old fixed names (`.nyawit-update.tmp`) could be pre-planted
/// as a symlink by another local process so extraction wrote
/// through it; a random suffix plus `create_new` extraction closes
/// that. Uniqueness comes from pid + a process counter + wall-clock
/// nanoseconds, and creation is exclusive, so a collision or a
/// planted file fails instead of being followed.
fn fresh_temp_path(dir: &Path, stem: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    dir.join(format!(
        ".nyawit-{stem}-{}-{unique}-{nanos:x}.tmp",
        std::process::id()
    ))
}

/// Create `out` exclusively (never following a pre-planted symlink
/// or truncating an existing file) and copy at most
/// [`MAX_EXTRACTED_BYTES`] from `reader` into it.
fn copy_capped(reader: &mut impl Read, out: &Path) -> Result<(), UpdateError> {
    copy_capped_limit(reader, out, MAX_EXTRACTED_BYTES)
}

fn copy_capped_limit(reader: &mut impl Read, out: &Path, limit: u64) -> Result<(), UpdateError> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)?;
    let copied = std::io::copy(&mut Read::take(&mut *reader, limit + 1), &mut file)?;
    if copied > limit {
        drop(file);
        let _ = std::fs::remove_file(out);
        return Err(UpdateError::ExtractedTooLarge(limit));
    }
    Ok(())
}

/// The executable inside a release archive.
#[cfg(not(target_os = "windows"))]
const BIN_NAME: &str = "nyawit";
#[cfg(target_os = "windows")]
const BIN_NAME: &str = "nyawit.exe";

/// The file name the previous binary is kept under, beside the running
/// executable, so an update can always be rolled back by swapping the two
/// files (see `docs/DISTRIBUSI.md`). One generation only: each update
/// replaces the previous backup with the version it replaces.
#[cfg(not(target_os = "windows"))]
pub(crate) const PREVIOUS_NAME: &str = "nyawit-previous";
#[cfg(target_os = "windows")]
pub(crate) const PREVIOUS_NAME: &str = "nyawit-previous.exe";

/// Where the previous binary for the executable at `exe` is kept.
pub(crate) fn previous_path_for(exe: &Path) -> Option<PathBuf> {
    exe.parent().map(|dir| dir.join(PREVIOUS_NAME))
}

/// Copies the executable at `exe` to its previous-binary path, replacing
/// any older backup. The copy keeps the executable permissions, so the
/// backup can be run as-is for a manual rollback.
pub(crate) fn back_up_current(exe: &Path) -> Result<PathBuf, UpdateError> {
    let previous = previous_path_for(exe).ok_or(UpdateError::NoExeDir)?;
    std::fs::copy(exe, &previous)?;
    Ok(previous)
}

/// Unpacks the binary from a downloaded archive and swaps it in for the
/// running executable. Blocking: decompression and file I/O.
///
/// The running binary is backed up to [`PREVIOUS_NAME`] first; if that
/// backup cannot be written the update is refused, so a successful update
/// always leaves a way back.
pub(crate) fn replace_running_binary(archive: &[u8]) -> Result<(), UpdateError> {
    let current = std::env::current_exe()?;
    let tmp = fresh_temp_path(current.parent().ok_or(UpdateError::NoExeDir)?, "update");
    extract_binary(archive, &tmp)?;
    verify_binary(&tmp)?;
    back_up_current(&current)?;
    self_replace::self_replace(&tmp)?;
    // The update is in place; a leftover temp file is no reason to fail it.
    if let Err(e) = std::fs::remove_file(&tmp) {
        log::warn!("could not remove {}: {e}", tmp.display());
    }
    Ok(())
}

/// Swaps the running executable with the previous binary kept beside it.
/// The two files exchange places, so rolling back twice returns to the
/// newer version. Returns the path now holding the version that was
/// running. Blocking: file I/O.
pub(crate) fn rollback_running_binary() -> Result<PathBuf, UpdateError> {
    let current = std::env::current_exe()?;
    let previous = previous_path_for(&current).ok_or(UpdateError::NoExeDir)?;
    if !previous.exists() {
        return Err(UpdateError::NoPrevious(previous));
    }
    verify_binary(&previous)?;
    exchange(&current, &previous)?;
    Ok(previous)
}

/// Exchanges two files through a temporary name in the same directory.
/// Renaming (never overwriting) is what lets this work on a running
/// executable: every platform allows renaming one, and the name the
/// process was launched from ends up holding the other file. If the
/// second rename fails, the first is undone so `current` is never left
/// missing.
fn exchange(current: &Path, previous: &Path) -> Result<(), UpdateError> {
    let dir = current.parent().ok_or(UpdateError::NoExeDir)?;
    let tmp = fresh_temp_path(dir, "rollback");
    std::fs::rename(current, &tmp)?;
    if let Err(e) = std::fs::rename(previous, current) {
        // Put the running binary back under its own name before failing.
        let _ = std::fs::rename(&tmp, current);
        return Err(e.into());
    }
    std::fs::rename(&tmp, previous)?;
    Ok(())
}

/// Refuses anything that doesn't start like an ELF, Mach-O or PE binary.
fn verify_binary(path: &Path) -> Result<(), UpdateError> {
    // Only the header is read: the file may be hundreds of MB and
    // its size was already capped at extraction.
    let mut magic = [0u8; 4];
    let read = std::fs::File::open(path)?.read(&mut magic)?;
    if read < 4 {
        return Err(UpdateError::TooSmall);
    }
    match magic {
        [0x7f, b'E', b'L', b'F']
        | [0xcf, 0xfa, 0xed, 0xfe]
        | [0xca, 0xfe, 0xba, 0xbe]
        | [0xbe, 0xba, 0xfe, 0xca]
        | [b'M', b'Z', _, _] => Ok(()),
        other => Err(UpdateError::NotABinary(other)),
    }
}

#[cfg(not(target_os = "windows"))]
fn extract_binary(archive: &[u8], out: &Path) -> Result<(), UpdateError> {
    use std::os::unix::fs::PermissionsExt;

    let mut tarball = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for (index, entry) in tarball.entries()?.enumerate() {
        if index >= MAX_ARCHIVE_ENTRIES {
            return Err(UpdateError::NotInArchive(BIN_NAME));
        }
        let mut entry = entry?;
        // The Linux tarball opens with a `nyawit/` directory entry, whose
        // file name is also `nyawit`.
        let is_binary = entry.header().entry_type().is_file()
            && entry
                .path()
                .is_ok_and(|p| p.file_name() == Some(std::ffi::OsStr::new(BIN_NAME)));
        if is_binary {
            if entry
                .header()
                .size()
                .is_ok_and(|size| size > MAX_EXTRACTED_BYTES)
            {
                return Err(UpdateError::ExtractedTooLarge(MAX_EXTRACTED_BYTES));
            }
            copy_capped(&mut entry, out)?;
            std::fs::set_permissions(out, std::fs::Permissions::from_mode(0o755))?;
            return Ok(());
        }
    }
    Err(UpdateError::NotInArchive(BIN_NAME))
}

#[cfg(target_os = "windows")]
fn extract_binary(archive: &[u8], out: &Path) -> Result<(), UpdateError> {
    let archive_error = |e: zip::result::ZipError| UpdateError::Archive(e.to_string());
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive)).map_err(archive_error)?;
    if zip.len() > MAX_ARCHIVE_ENTRIES {
        return Err(UpdateError::NotInArchive(BIN_NAME));
    }
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(archive_error)?;
        if entry
            .name()
            .map_err(archive_error)?
            .rsplit(['/', '\\'])
            .next()
            == Some(BIN_NAME)
        {
            if entry.size() > MAX_EXTRACTED_BYTES {
                return Err(UpdateError::ExtractedTooLarge(MAX_EXTRACTED_BYTES));
            }
            copy_capped(&mut entry, out)?;
            return Ok(());
        }
    }
    Err(UpdateError::NotInArchive(BIN_NAME))
}

#[cfg(all(test, not(target_os = "windows")))]
mod tests {
    use std::io::Write;

    use super::*;

    fn tarball(name: &str, content: &[u8]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, content).unwrap();
        let tar = builder.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&tar).unwrap();
        gz.finish().unwrap()
    }

    /// A file path of the test's own under the temp dir, removed on drop so a
    /// failing test leaves nothing behind.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("nyawit-update-{name}-{}", std::process::id()));
            let _ = std::fs::remove_file(&path);
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn the_binary_is_found_anywhere_in_the_tarball() {
        let out = Scratch::new("found");
        let archive = tarball("nyawit/nyawit", b"\x7fELF and the rest");
        extract_binary(&archive, &out.0).unwrap();
        verify_binary(&out.0).unwrap();
        assert_eq!(std::fs::read(&out.0).unwrap(), b"\x7fELF and the rest");
    }

    /// Laid out the way release.yml packs Linux builds: the `nyawit/`
    /// directory entry first, then the binary inside it.
    #[test]
    fn the_binary_is_found_after_its_directory_entry() {
        let mut builder = tar::Builder::new(Vec::new());
        let mut dir = tar::Header::new_gnu();
        dir.set_entry_type(tar::EntryType::Directory);
        dir.set_size(0);
        dir.set_mode(0o755);
        builder
            .append_data(&mut dir, "nyawit/", std::io::empty())
            .unwrap();
        let binary = b"\x7fELF and the rest";
        let mut file = tar::Header::new_gnu();
        file.set_size(binary.len() as u64);
        file.set_mode(0o755);
        builder
            .append_data(&mut file, "nyawit/nyawit", &binary[..])
            .unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&builder.into_inner().unwrap()).unwrap();

        let out = Scratch::new("after-dir");
        extract_binary(&gz.finish().unwrap(), &out.0).unwrap();
        assert_eq!(std::fs::read(&out.0).unwrap(), binary);
    }

    #[test]
    fn an_archive_without_the_binary_is_an_error() {
        let out = Scratch::new("missing");
        let err = extract_binary(&tarball("nyawit/README", b"hi"), &out.0).unwrap_err();
        assert_eq!(err.to_string(), "'nyawit' not found in archive");
    }

    #[test]
    fn non_binaries_are_refused() {
        let out = Scratch::new("refused");
        std::fs::write(&out.0, b"<html>").unwrap();
        assert!(matches!(
            verify_binary(&out.0),
            Err(UpdateError::NotABinary(_))
        ));
        std::fs::write(&out.0, b"MZ").unwrap();
        assert!(matches!(verify_binary(&out.0), Err(UpdateError::TooSmall)));
    }

    /// A scratch directory of the test's own, removed on drop.
    struct ScratchDir(std::path::PathBuf);

    impl ScratchDir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("nyawit-update-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_previous_binary_sits_beside_the_executable() {
        let exe = Path::new("/opt/nyawit/nyawit");
        assert_eq!(
            previous_path_for(exe).unwrap(),
            Path::new("/opt/nyawit").join(PREVIOUS_NAME)
        );
    }

    #[test]
    fn backing_up_keeps_one_generation_of_the_old_binary() {
        let dir = ScratchDir::new("backup");
        let exe = dir.0.join(BIN_NAME);
        std::fs::write(&exe, b"\x7fELF version one").unwrap();
        let previous = back_up_current(&exe).unwrap();
        assert_eq!(previous, dir.0.join(PREVIOUS_NAME));
        assert_eq!(std::fs::read(&previous).unwrap(), b"\x7fELF version one");

        // The next update replaces the backup with the version it replaces.
        std::fs::write(&exe, b"\x7fELF version two").unwrap();
        back_up_current(&exe).unwrap();
        assert_eq!(std::fs::read(&previous).unwrap(), b"\x7fELF version two");
        // The running binary itself is untouched by the backup.
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF version two");
    }

    #[test]
    fn rollback_exchanges_the_two_binaries_and_back() {
        let dir = ScratchDir::new("rollback");
        let exe = dir.0.join(BIN_NAME);
        let previous = dir.0.join(PREVIOUS_NAME);
        std::fs::write(&exe, b"\x7fELF new").unwrap();
        std::fs::write(&previous, b"\x7fELF old").unwrap();

        exchange(&exe, &previous).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF old");
        assert_eq!(std::fs::read(&previous).unwrap(), b"\x7fELF new");
        assert!(
            std::fs::read_dir(&dir.0).unwrap().all(|e| !e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains("rollback")),
            "no rollback temp left behind"
        );

        // Rolling back twice returns to the newer version.
        exchange(&exe, &previous).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELF new");
        assert_eq!(std::fs::read(&previous).unwrap(), b"\x7fELF old");
    }
    #[test]
    fn extraction_refuses_a_preplanted_output_and_caps_decompression() {
        // A pre-existing output (e.g. a planted symlink target path)
        // is never truncated or followed: create_new refuses it.
        let out = Scratch::new("planted");
        std::fs::write(&out.0, b"planted").unwrap();
        let archive = tarball("nyawit/nyawit", b"\x7fELF and the rest");
        assert!(extract_binary(&archive, &out.0).is_err());
        assert_eq!(std::fs::read(&out.0).unwrap(), b"planted");

        // copy_capped stops at the cap instead of filling the disk.
        let capped = Scratch::new("capped");
        let mut big = std::io::repeat(b'x').take(1_010);
        assert!(matches!(
            copy_capped_limit(&mut big, &capped.0, 1_000),
            Err(UpdateError::ExtractedTooLarge(_))
        ));
        assert!(!capped.0.exists(), "oversized extraction is removed");
    }

    #[test]
    fn temp_paths_are_unpredictable_and_distinct() {
        let dir = Path::new("/tmp");
        let a = fresh_temp_path(dir, "update");
        let b = fresh_temp_path(dir, "update");
        assert_ne!(a, b);
        assert!(!a.ends_with(".nyawit-update.tmp"));
    }
}
