//! Big files where records are written one after another. Nothing is ever changed in them.

mod container;
mod container_scan;
mod container_store;
mod record;

pub use container::Container;
pub use container_scan::ContainerScan;
pub use container_store::ContainerStore;
pub use record::{RECORD_HEADER_SIZE, RecordHeader, RecordKind};

/// Where a record starts
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Location {
    pub container: u64,
    pub offset: u64,
}
