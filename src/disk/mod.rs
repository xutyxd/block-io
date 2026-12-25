//! What the engine needs from a disk. There are two: the real one, and the one of the tests, which cuts the power.

mod real_disk;

use std::io;
use std::sync::Arc;

pub use real_disk::RealDisk;

/// A folder without subfolders
pub trait Disk: Send + Sync {
    /// Names of all its files
    fn list(&self) -> io::Result<Vec<String>>;
    /// New empty file. If it exists, its content is lost
    fn create(&self, name: &str) -> io::Result<Arc<dyn DiskFile>>;
    fn open(&self, name: &str) -> io::Result<Arc<dyn DiskFile>>;
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    fn remove(&self, name: &str) -> io::Result<()>;
    /// Names created, renamed and removed are only safe after this
    fn sync_names(&self) -> io::Result<()>;
    /// What can still be written in the whole disk
    fn free_size(&self) -> io::Result<u64>;
}

/// Files are read and written by position, so many threads can share them
pub trait DiskFile: Send + Sync {
    fn size(&self) -> io::Result<u64>;
    /// Fills the whole buffer, or fails
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()>;
    fn write_at(&self, bytes: &[u8], offset: u64) -> io::Result<()>;
    /// Cuts the file, or makes it longer with zeros
    fn set_size(&self, size: u64) -> io::Result<()>;
    /// Makes the file this long and takes its space from the disk, so writing in it can not run out of space
    fn reserve(&self, size: u64) -> io::Result<()>;
    /// What was written is only safe after this
    fn sync(&self) -> io::Result<()>;
}
