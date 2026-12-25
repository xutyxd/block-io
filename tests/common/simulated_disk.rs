use std::collections::BTreeMap;
use std::io;
use std::mem::take;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use block_io::disk::{Disk, DiskFile};

use super::Random;

const SECTOR: usize = 512;

/// Counts everything that changes the disks, and fails when it is told
pub struct Power(Mutex<PowerState>);

#[derive(Default)]
struct PowerState {
    operations: u64,
    /// In this operation the power goes, and nothing else works
    cut_at: Option<u64>,
    /// Only this operation fails
    fail_at: Option<u64>,
    is_off: bool,
    /// Syncs take their time, so other threads can do things meanwhile
    has_slow_syncs: bool,
}

impl Power {
    pub fn new(cut_at: Option<u64>, fail_at: Option<u64>) -> Arc<Power> {
        Arc::new(Power(Mutex::new(PowerState {
            cut_at,
            fail_at,
            ..PowerState::default()
        })))
    }

    pub fn with_slow_syncs(self: Arc<Power>) -> Arc<Power> {
        self.0.lock().unwrap().has_slow_syncs = true;

        self
    }

    pub fn turn_off(&self) {
        self.0.lock().unwrap().is_off = true;
    }

    /// The syncs of the threads with this name do not end until the power goes
    pub const HELD_THREAD: &str = "held";

    fn wait_sync(&self) {
        while thread::current().name() == Some(Power::HELD_THREAD) && !self.is_off() {
            thread::sleep(Duration::from_millis(1));
        }

        let is_slow = self.0.lock().unwrap().has_slow_syncs;

        if is_slow {
            thread::sleep(Duration::from_micros(200));
        }
    }

    pub fn is_off(&self) -> bool {
        self.0.lock().unwrap().is_off
    }

    pub fn operations(&self) -> u64 {
        self.0.lock().unwrap().operations
    }

    fn change(&self) -> io::Result<()> {
        let mut state = self.0.lock().unwrap();

        if state.is_off {
            return Err(io::Error::other("without power"));
        }

        state.operations += 1;

        if state.cut_at == Some(state.operations) {
            state.is_off = true;
            return Err(io::Error::other("power cut"));
        }

        if state.fail_at == Some(state.operations) {
            return Err(io::Error::other("failed operation"));
        }

        Ok(())
    }

    fn read(&self) -> io::Result<()> {
        if self.is_off() {
            return Err(io::Error::other("without power"));
        }

        Ok(())
    }
}

/// Disk in memory that behaves like the worst real one
///
/// What is written can be read at once, but it only survives a power cut if it was synced. The rest survives or not by
/// chance: each sector of each write, each change of size and each change of name.
#[derive(Clone)]
pub struct SimulatedDisk {
    power: Arc<Power>,
    state: Arc<Mutex<DiskState>>,
}

#[derive(Default)]
struct DiskState {
    files: Vec<FileState>,
    names: BTreeMap<String, usize>,
    safe_names: BTreeMap<String, usize>,
    waiting_names: Vec<NameChange>,
    /// What fits in it. Without it, it is never full
    capacity: Option<u64>,
}

#[derive(Default, Clone)]
struct FileState {
    content: Vec<u8>,
    safe_content: Vec<u8>,
    waiting: Vec<FileChange>,
}

#[derive(Clone)]
struct FileChange {
    /// Its sync failed. The next one will say that everything is fine, but this is still not safe. Linux does that
    lost: bool,
    kind: FileChangeKind,
}

#[derive(Clone)]
enum FileChangeKind {
    Write(usize, Vec<u8>),
    Size(usize),
}

enum NameChange {
    Add(String, usize),
    Remove(String),
    Rename(String, String, usize),
}

struct SimulatedFile {
    disk: SimulatedDisk,
    number: usize,
}

impl SimulatedDisk {
    pub fn new(power: Arc<Power>) -> SimulatedDisk {
        SimulatedDisk {
            power,
            state: Arc::default(),
        }
    }

    /// With more than this it is full, and writing fails
    pub fn with_capacity(self, capacity: u64) -> SimulatedDisk {
        self.state.lock().unwrap().capacity = Some(capacity);

        self
    }

    /// The disk after a power cut: what was not synced depends on the chance
    pub fn restart(&self, random: &mut Random, power: Arc<Power>) -> SimulatedDisk {
        let state = self.state.lock().unwrap();
        let mut names = state.safe_names.clone();

        for change in &state.waiting_names {
            if random.below(2) == 0 {
                continue;
            }

            match change {
                NameChange::Add(name, file) => {
                    names.insert(name.clone(), *file);
                }
                NameChange::Remove(name) => {
                    names.remove(name);
                }
                NameChange::Rename(from, to, file) => {
                    names.remove(from);
                    names.insert(to.clone(), *file);
                }
            }
        }

        let mut files = Vec::new();

        for file in &state.files {
            let mut content = file.safe_content.clone();

            for change in &file.waiting {
                match &change.kind {
                    FileChangeKind::Size(size) if random.below(2) == 0 => content.resize(*size, 0),
                    FileChangeKind::Size(_) => {}
                    FileChangeKind::Write(offset, bytes) => survive(&mut content, *offset, bytes, random),
                }
            }

            files.push(FileState {
                safe_content: content.clone(),
                content,
                waiting: Vec::new(),
            });
        }

        SimulatedDisk {
            power,
            state: Arc::new(Mutex::new(DiskState {
                files,
                safe_names: names.clone(),
                names,
                waiting_names: Vec::new(),
                capacity: state.capacity,
            })),
        }
    }

    /// Changes a file directly, like a disk that is getting old
    pub fn damage(&self, name: &str, change: impl FnOnce(&mut Vec<u8>)) {
        let mut state = self.state.lock().unwrap();
        let number = state.names[name];
        let file = &mut state.files[number];

        change(&mut file.content);
        file.safe_content = file.content.clone();
    }

    pub fn names(&self) -> Vec<String> {
        self.state.lock().unwrap().names.keys().cloned().collect()
    }

    fn file(&self, number: usize) -> Arc<dyn DiskFile> {
        Arc::new(SimulatedFile {
            disk: self.clone(),
            number,
        })
    }
}

/// Some sectors of a write arrive to the disk, and others do not
fn survive(content: &mut Vec<u8>, offset: usize, bytes: &[u8], random: &mut Random) {
    // Many writes arrive complete or do not arrive at all
    let chance = random.below(3);
    let end = offset + bytes.len();
    let mut position = offset;

    while position < end {
        let next = ((position / SECTOR + 1) * SECTOR).min(end);
        let survives = chance == 0 || (chance == 1 && random.below(2) == 0);

        if survives {
            if content.len() < next {
                content.resize(next, 0);
            }

            content[position..next].copy_from_slice(&bytes[position - offset..next - offset]);
        }

        position = next;
    }
}

fn not_found() -> io::Error {
    io::Error::from(io::ErrorKind::NotFound)
}

impl Disk for SimulatedDisk {
    fn list(&self) -> io::Result<Vec<String>> {
        self.power.read()?;

        Ok(self.names())
    }

    fn create(&self, name: &str) -> io::Result<Arc<dyn DiskFile>> {
        let mut state = self.state.lock().unwrap();
        let number = state.files.len();
        self.power.change()?;

        state.files.push(FileState::default());
        state.names.insert(name.to_string(), number);
        state.waiting_names.push(NameChange::Add(name.to_string(), number));
        drop(state);

        Ok(self.file(number))
    }

    fn open(&self, name: &str) -> io::Result<Arc<dyn DiskFile>> {
        self.power.read()?;
        let number = self.state.lock().unwrap().names.get(name).copied();

        Ok(self.file(number.ok_or_else(not_found)?))
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        self.power.change()?;

        let number = state.names.remove(from).ok_or_else(not_found)?;
        state.names.insert(to.to_string(), number);
        state
            .waiting_names
            .push(NameChange::Rename(from.to_string(), to.to_string(), number));

        Ok(())
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        self.power.change()?;

        state.names.remove(name).ok_or_else(not_found)?;
        state.waiting_names.push(NameChange::Remove(name.to_string()));

        Ok(())
    }

    fn sync_names(&self) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        self.power.change()?;

        state.waiting_names.clear();
        state.safe_names = state.names.clone();

        Ok(())
    }

    fn free_size(&self) -> io::Result<u64> {
        self.power.read()?;

        Ok(self.state.lock().unwrap().free_size())
    }
}

impl DiskState {
    fn free_size(&self) -> u64 {
        let used: usize = self
            .names
            .values()
            .map(|number| self.files[*number].content.len())
            .sum();

        self.capacity.unwrap_or(u64::MAX / 2).saturating_sub(used as u64)
    }
}

impl SimulatedFile {
    /// Applies a change. With a power cut it could arrive to the disk anyway, but nobody knows
    fn change(&self, kind: FileChangeKind) -> io::Result<()> {
        let mut state = self.disk.state.lock().unwrap();
        let result = self.disk.power.change();
        let free_size = state.free_size() as usize;
        let file = &mut state.files[self.number];
        let end = match &kind {
            FileChangeKind::Size(size) => *size,
            FileChangeKind::Write(offset, bytes) => offset + bytes.len(),
        };

        if end.saturating_sub(file.content.len()) > free_size {
            return Err(io::Error::from(io::ErrorKind::StorageFull));
        }

        match &kind {
            FileChangeKind::Size(size) => file.content.resize(*size, 0),
            FileChangeKind::Write(offset, bytes) => {
                let end = offset + bytes.len();

                if file.content.len() < end {
                    file.content.resize(end, 0);
                }

                file.content[*offset..end].copy_from_slice(bytes);
            }
        }

        file.waiting.push(FileChange { lost: false, kind });

        result
    }
}

impl DiskFile for SimulatedFile {
    fn size(&self) -> io::Result<u64> {
        self.disk.power.read()?;

        Ok(self.disk.state.lock().unwrap().files[self.number].content.len() as u64)
    }

    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        self.disk.power.read()?;

        let state = self.disk.state.lock().unwrap();
        let start = offset as usize;
        let bytes = state.files[self.number].content.get(start..start + buffer.len());
        buffer.copy_from_slice(bytes.ok_or(io::Error::from(io::ErrorKind::UnexpectedEof))?);

        Ok(())
    }

    fn write_at(&self, bytes: &[u8], offset: u64) -> io::Result<()> {
        self.change(FileChangeKind::Write(offset as usize, bytes.to_vec()))
    }

    fn set_size(&self, size: u64) -> io::Result<()> {
        self.change(FileChangeKind::Size(size as usize))
    }

    fn reserve(&self, size: u64) -> io::Result<()> {
        let current = self.size()?;

        self.change(FileChangeKind::Size(size.max(current) as usize))
    }

    fn sync(&self) -> io::Result<()> {
        self.disk.power.wait_sync();
        let mut state = self.disk.state.lock().unwrap();
        let result = self.disk.power.change();
        let file = &mut state.files[self.number];

        if result.is_err() {
            file.waiting.iter_mut().for_each(|change| change.lost = true);

            return result;
        }

        // What is not lost is safe now. The rest never arrives to the disk, but it can still be read until a restart
        for change in take(&mut file.waiting) {
            if change.lost {
                continue;
            }

            match change.kind {
                FileChangeKind::Size(size) => file.safe_content.resize(size, 0),
                FileChangeKind::Write(offset, bytes) => {
                    let end = offset + bytes.len();

                    if file.safe_content.len() < end {
                        file.safe_content.resize(end, 0);
                    }

                    file.safe_content[offset..end].copy_from_slice(&bytes);
                }
            }
        }

        Ok(())
    }
}
