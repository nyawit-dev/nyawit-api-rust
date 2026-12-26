use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Replaces `path` with `bytes` so that a reader, or a crash, sees either
/// the old content or the new, never a truncated file: the bytes go to a
/// sibling file first, which is then renamed over `path`.
pub(crate) fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut last_error = None;
    for _ in 0..16 {
        let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp = temp_path(path, nanos, unique);
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let written = file.write_all(bytes).and_then(|()| file.sync_all());
        drop(file);
        match written.and_then(|()| std::fs::rename(&temp, path)) {
            Ok(()) => {
                #[cfg(unix)]
                if let Some(parent) = path.parent()
                    && let Ok(dir) = std::fs::File::open(parent)
                {
                    let _ = dir.sync_all();
                }
                return Ok(());
            }
            Err(e) => {
                let _ = std::fs::remove_file(&temp);
                last_error = Some(e);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| io::Error::other("could not create a unique temp file")))
}

/// `.name.tmp-<pid>-<nanos>-<counter>` beside `path`: unique per
/// write, so concurrent writers never share (and clobber) a temp.
fn temp_path(path: &Path, nanos: u128, unique: u64) -> PathBuf {
    let name = path
        .file_name()
        .map_or_else(Default::default, |n| n.to_string_lossy());
    path.with_file_name(format!(
        ".{name}.tmp-{}-{nanos}-{unique}",
        std::process::id()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_the_file_and_leaves_no_temp_file_behind() {
        let dir = nyawit_testkit::TempDir::new("atomic");
        let path = dir.path().join("a.json");
        write(&path, b"one").unwrap();
        write(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["a.json"]);
    }

    #[test]
    fn a_failed_write_keeps_the_old_content() {
        let dir = nyawit_testkit::TempDir::new("atomic-fail");
        let path = dir.path().join("a.json");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("blocker"), "old").unwrap();
        assert!(
            write(&path, b"new").is_err(),
            "renaming over a non-empty directory fails"
        );
        assert_eq!(std::fs::read(path.join("blocker")).unwrap(), b"old");
    }
}
