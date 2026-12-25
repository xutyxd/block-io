use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::container::Container;
use crate::common::lock;
use crate::disk::Disk;
use crate::error::EngineError;

/// Files open at the same time. There can be thousands of containers, and the system limits the open files
const MAX_OPEN: usize = 512;

/// Containers of a folder
pub struct ContainerStore {
    disk: Arc<dyn Disk>,
    opened: Mutex<HashMap<u64, Arc<Container>>>,
}

impl ContainerStore {
    pub fn new(disk: Arc<dyn Disk>) -> ContainerStore {
        ContainerStore {
            disk,
            opened: Mutex::new(HashMap::new()),
        }
    }

    pub fn disk(&self) -> &dyn Disk {
        self.disk.as_ref()
    }

    /// Ids of all the containers, in the order they were created
    pub fn list(&self) -> Result<Vec<u64>, EngineError> {
        let names = self.disk.list()?;
        let mut ids: Vec<u64> = names.iter().filter_map(|name| Container::id_from_name(name)).collect();
        ids.sort();

        Ok(ids)
    }

    /// Nothing if its header is damaged
    pub fn find(&self, id: u64) -> Result<Option<Arc<Container>>, EngineError> {
        let mut opened = lock(&self.opened)?;

        if let Some(container) = opened.get(&id) {
            return Ok(Some(container.clone()));
        }

        let Some(container) = Container::open(self.disk(), id)? else {
            return Ok(None);
        };
        let container = Arc::new(container);
        // Close any other to not have too many. Who is using it keeps it open
        if opened.len() >= MAX_OPEN {
            let other = opened.keys().next().copied().unwrap_or(0);
            opened.remove(&other);
        }

        opened.insert(id, container.clone());

        Ok(Some(container))
    }

    pub fn get(&self, id: u64) -> Result<Arc<Container>, EngineError> {
        self.find(id)?.ok_or(EngineError::RecordDamaged)
    }

    pub fn add(&self, container: Arc<Container>) -> Result<(), EngineError> {
        lock(&self.opened)?.insert(container.id, container);

        Ok(())
    }

    /// Deletes the file of a container
    pub fn remove(&self, id: u64) -> Result<(), EngineError> {
        lock(&self.opened)?.remove(&id);
        self.disk.remove(&Container::name(id))?;

        Ok(())
    }

    /// Deletes containers that were never published
    pub fn remove_temporary(&self) -> Result<(), EngineError> {
        for name in self.disk.list()? {
            if name.ends_with(".tmp") {
                self.disk.remove(&name)?;
            }
        }

        Ok(())
    }
}
