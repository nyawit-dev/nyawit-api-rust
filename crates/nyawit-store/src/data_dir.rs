use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

use crate::FileStore;

const LOCK_FILE: &str = "nyawit.lock";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnly {
    InUse,
}

impl fmt::Display for ReadOnly {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InUse => {
                "Nyawit API is already open in another window, so changes made here aren't saved."
            }
        })
    }
}

#[derive(Debug)]
pub struct AppData {
    pub store: FileStore,
    pub read_only: Option<ReadOnly>,
    pub lock: DataDirLock,
}

#[derive(Debug)]
pub struct DataDirLock {
    _file: Option<File>,
}

pub fn open_app_data(data_dir: &Path) -> Result<AppData, String> {
    create_private_dir(data_dir)
        .map_err(|e| format!("cannot create {}: {e}", data_dir.display()))?;
    let lock =
        lock_dir(data_dir).map_err(|e| format!("cannot lock {}: {e}", data_dir.display()))?;
    let read_only = lock.is_none().then_some(ReadOnly::InUse);
    let lock = lock.unwrap_or(DataDirLock { _file: None });
    let store = FileStore::open(data_dir).map_err(|e| e.to_string())?;
    Ok(AppData {
        store,
        read_only,
        lock,
    })
}

pub(crate) fn lock_dir(data_dir: &Path) -> io::Result<Option<DataDirLock>> {
    create_private_dir(data_dir)?;
    let file = private_file(&data_dir.join(LOCK_FILE))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(DataDirLock { _file: Some(file) })),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => {
            log::warn!("cannot lock {}: {e}", data_dir.display());
            Ok(Some(DataDirLock { _file: None }))
        }
    }
}

pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    restrict(dir, 0o700)
}

fn private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

#[cfg(unix)]
pub(crate) fn restrict(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
pub(crate) fn restrict(_: &Path, _: u32) -> io::Result<()> {
    Ok(())
}
