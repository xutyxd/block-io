use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustix::fs::FallocateFlags;
use rustix::io::Errno;

use super::{Disk, DiskFile};
use crate::error::EngineError;

const LOCK_FILE: &str = "lock";

pub struct RealDisk {
    folder: PathBuf,
    /// Locked while it is open. The system frees it, even if the process dies
    _lock: File,
}

struct RealFile {
    file: File,
}

impl RealDisk {
    /// Creates the folder if it does not exist. Only one process can have it open
    pub fn open(folder: &Path) -> Result<RealDisk, EngineError> {
        fs::create_dir_all(folder)?;
        // Take the folder for this process
        let lock = File::create(folder.join(LOCK_FILE))?;

        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(EngineError::AlreadyOpen),
            Err(TryLockError::Error(error)) => return Err(EngineError::Io(error)),
        }

        Ok(RealDisk {
            folder: folder.to_path_buf(),
            _lock: lock,
        })
    }
}

impl Disk for RealDisk {
    fn list(&self) -> io::Result<Vec<String>> {
        let mut names = Vec::new();

        for entry in fs::read_dir(&self.folder)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            // The lock is not data
            if name != LOCK_FILE {
                names.push(name);
            }
        }

        Ok(names)
    }

    fn create(&self, name: &str) -> io::Result<Arc<dyn DiskFile>> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(true);
        let file = options.open(self.folder.join(name))?;

        Ok(Arc::new(RealFile { file }))
    }

    fn open(&self, name: &str) -> io::Result<Arc<dyn DiskFile>> {
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        let file = options.open(self.folder.join(name))?;

        Ok(Arc::new(RealFile { file }))
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        fs::rename(self.folder.join(from), self.folder.join(to))
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        fs::remove_file(self.folder.join(name))
    }

    fn sync_names(&self) -> io::Result<()> {
        // In Linux the names belong to the folder, and the folder is synced like a file
        File::open(&self.folder)?.sync_all()
    }

    fn free_size(&self) -> io::Result<u64> {
        let volume = rustix::fs::statvfs(&self.folder)?;

        Ok(volume.f_bavail * volume.f_frsize)
    }
}

impl DiskFile for RealFile {
    fn size(&self) -> io::Result<u64> {
        Ok(self.file.metadata()?.len())
    }

    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        self.file.read_exact_at(buffer, offset)
    }

    fn write_at(&self, bytes: &[u8], offset: u64) -> io::Result<()> {
        self.file.write_all_at(bytes, offset)
    }

    fn set_size(&self, size: u64) -> io::Result<()> {
        self.file.set_len(size)
    }

    fn reserve(&self, size: u64) -> io::Result<()> {
        match rustix::fs::fallocate(&self.file, FallocateFlags::empty(), 0, size) {
            Ok(()) => Ok(()),
            // Some file systems can not reserve: at least the size is right
            Err(Errno::OPNOTSUPP) => self.file.set_len(size),
            Err(error) => Err(error.into()),
        }
    }

    fn sync(&self) -> io::Result<()> {
        // Content and size. Dates are not worth another write
        self.file.sync_data()
    }
}
