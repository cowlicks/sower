//! Where the blocks of files being shared or downloaded are kept.

use std::{
    fs::{self, File, TryLockError},
    path::PathBuf,
};

use anyhow::{Context, Result, bail};
use corestore::Corestore;
use tempfile::TempDir;

use crate::file_key::FileKey;

pub(crate) struct Storage {
    dir: PathBuf,
}

/// An open store. Its storage stays open, or if temporary stays there, for as long as this does.
pub(crate) struct OpenStore {
    pub(crate) store: Corestore,
    _held: Held,
}

/// Why the blocks of a file are kept between runs, which decides where.
#[derive(Debug, Clone, Copy)]
pub(crate) enum KeptFor {
    /// To share the file after it is downloaded, until the user deletes it.
    Seeding,
    /// To pick a download up where it stopped. Deleted once the file is saved.
    Resuming,
}

impl KeptFor {
    fn folder(self) -> &'static str {
        match self {
            Self::Seeding => "seeds",
            Self::Resuming => "downloads",
        }
    }

    fn doing(self) -> &'static str {
        match self {
            Self::Seeding => "seeding",
            Self::Resuming => "getting",
        }
    }
}

/// Only held on to for what dropping it does.
#[allow(dead_code)]
enum Held {
    Temporary(TempDir),
    Locked(File),
}

impl Storage {
    /// In `dir`, or else in the user's home folder.
    pub(crate) fn new(dir: Option<PathBuf>) -> Result<Self> {
        let dir = match dir {
            Some(dir) => dir,
            None => std::env::home_dir()
                .context("you have no home folder, so say where to keep data with --storage")?
                .join(".sower"),
        };
        Ok(Self { dir })
    }

    /// A new store, deleted when dropped. Not in the system's temporary folder, which is often in
    /// memory and too small for large files.
    pub(crate) async fn open_temporary(&self) -> Result<OpenStore> {
        let parent = self.dir.join("temporary");
        fs::create_dir_all(&parent).with_context(|| format!("could not create {parent:?}"))?;
        let dir = TempDir::new_in(&parent)
            .with_context(|| format!("could not create a folder in {parent:?}"))?;
        Ok(OpenStore {
            store: Corestore::new_disk(dir.path()).await?,
            _held: Held::Temporary(dir),
        })
    }

    /// The store that keeps the file with this key, which may have some or all of it already.
    pub(crate) async fn open_kept(&self, key: &FileKey, kept_for: KeptFor) -> Result<OpenStore> {
        let dir = self.kept_dir(key, kept_for);
        fs::create_dir_all(&dir).with_context(|| format!("could not create {dir:?}"))?;
        // Two processes writing to one store would corrupt it.
        let lock = File::create(dir.join("lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                bail!("another sower is already {} this file", kept_for.doing())
            }
            Err(TryLockError::Error(error)) => {
                return Err(error).with_context(|| format!("could not lock {dir:?}"));
            }
        }
        Ok(OpenStore {
            store: Corestore::new_disk(&dir).await?,
            _held: Held::Locked(lock),
        })
    }

    /// Delete what is kept of the file with this key. Its store must be closed.
    pub(crate) fn delete_kept(&self, key: &FileKey, kept_for: KeptFor) -> Result<()> {
        let dir = self.kept_dir(key, kept_for);
        fs::remove_dir_all(&dir).with_context(|| format!("could not delete {dir:?}"))
    }

    fn kept_dir(&self, key: &FileKey, kept_for: KeptFor) -> PathBuf {
        self.dir.join(kept_for.folder()).join(key.to_string())
    }
}
