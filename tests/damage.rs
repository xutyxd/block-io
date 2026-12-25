//! The disk changes what was already safe: it has to be noticed, and nothing else can be lost

mod common;

use std::sync::Arc;

use block_io::{BlobId, Engine, EngineError, EngineOptions};
use common::{Power, Random, SimulatedDisk, read_all, small_options, store};

struct Disks {
    containers: SimulatedDisk,
    index: SimulatedDisk,
}

fn disk() -> SimulatedDisk {
    SimulatedDisk::new(Power::new(None, None))
}

impl Disks {
    fn new() -> Disks {
        Disks {
            containers: disk(),
            index: disk(),
        }
    }

    fn open(&self) -> Engine {
        let containers = Arc::new(self.containers.clone());

        Engine::open_in(containers, Arc::new(self.index.clone()), small_options()).unwrap()
    }

    /// Changes a byte of a content that is stored without compression
    fn damage(&self, content: &[u8]) {
        for name in self.containers.names() {
            self.containers.damage(&name, |file| {
                let found = file.windows(32).position(|bytes| bytes == &content[..32]);

                if let Some(position) = found {
                    file[position + 5] ^= 1;
                }
            });
        }
    }
}

/// Some blobs with different contents, enough to seal many containers
fn fill(engine: &Engine) -> Vec<(BlobId, Vec<u8>)> {
    let contents = (0..40).map(|seed| Random(seed).bytes(3_000));

    contents.map(|content| (store(engine, &content), content)).collect()
}

fn check(engine: &Engine, blobs: &[(BlobId, Vec<u8>)]) {
    for (id, content) in blobs {
        assert!(read_all(engine, *id).unwrap() == *content);
    }
}

#[test]
fn should_notice_a_damaged_chunk_and_repair_it() {
    let disks = Disks::new();
    let engine = disks.open();
    let mut blobs = fill(&engine);
    let (damaged, content) = blobs.remove(3);
    disks.damage(&content);

    let report = engine.verify().unwrap();
    assert_eq!((report.damaged_chunks.len(), report.damaged_blobs), (1, vec![damaged]));
    assert!(matches!(read_all(&engine, damaged), Err(EngineError::ChunkDamaged(_))));
    check(&engine, &blobs);
    // Uploading it again repairs the first one too
    store(&engine, &content);
    assert!(engine.verify().unwrap().is_fine());
    assert!(read_all(&engine, damaged).unwrap() == content);
}

#[test]
fn should_keep_the_good_copy_without_index() {
    let mut disks = Disks::new();
    let engine = disks.open();
    let blobs = fill(&engine);
    let (_, content) = &blobs[3];
    disks.damage(content);
    engine.verify().unwrap();
    // The good copy is in the active container, and the damaged one goes to a newer one
    for (id, _) in &blobs[4..12] {
        engine.delete(*id).unwrap();
    }

    engine.maintain().unwrap();
    store(&engine, content);
    let left = [&blobs[..4], &blobs[12..]].concat();
    check(&engine, &left);
    drop(engine);

    disks.index = disk();
    let engine = disks.open();
    check(&engine, &left);
    // The blob uploaded twice, and the damaged record is garbage
    assert!(engine.verify().unwrap().is_fine());
}

#[test]
fn should_lose_only_what_is_damaged_in_a_container() {
    let mut disks = Disks::new();
    let engine = disks.open();
    let blobs = fill(&engine);
    engine.close().unwrap();
    // A whole piece of the first container, headers included
    let name = disks.containers.names().remove(0);
    disks.containers.damage(&name, |file| file[5_000..9_000].fill(0xAA));

    for has_index in [true, false] {
        if !has_index {
            disks.index = disk();
        }

        let engine = disks.open();
        let report = engine.verify().unwrap();
        let damaged = report.damaged_blobs.len();
        let readable = blobs.iter().filter(|(id, _)| read_all(&engine, *id).is_ok()).count();

        assert!((1..=4).contains(&damaged) || !has_index, "{damaged}");
        assert!(readable >= 36, "{readable}");
        // Without index, a blob without its manifest does not exist. The rest of them must be reported
        let ids = engine.list(None, 100).unwrap();
        assert_eq!(ids.len() - damaged, readable);
        engine.close().unwrap();
    }
}

#[test]
fn should_open_a_container_with_a_damaged_header() {
    let mut disks = Disks::new();
    let engine = disks.open();
    let blobs = fill(&engine);
    engine.close().unwrap();
    let name = disks.containers.names().remove(0);
    disks.containers.damage(&name, |file| file[..64].fill(0));

    check(&disks.open(), &blobs);
    disks.index = disk();
    check(&disks.open(), &blobs);
}

#[test]
fn should_continue_without_a_container() {
    let disks = Disks::new();
    let engine = disks.open();
    let blobs = fill(&engine);
    engine.close().unwrap();
    // Neither its header nor its copy
    let name = disks.containers.names().remove(0);
    disks.containers.damage(&name, |file| file.fill(0));

    let engine = disks.open();
    assert_eq!(engine.recovery().damaged_containers, [1]);
    let readable = blobs.iter().filter(|(id, _)| read_all(&engine, *id).is_ok()).count();
    assert!(readable >= 25, "{readable}");
    // It can still be used, and the file is still there
    let id = store(&engine, b"new");
    engine.maintain().unwrap();
    engine.close().unwrap();
    assert_eq!(read_all(&disks.open(), id).unwrap(), b"new");
    assert!(disks.containers.names().contains(&name));
}

#[test]
fn should_rebuild_a_damaged_index() {
    let disks = Disks::new();
    let engine = disks.open();
    let blobs = fill(&engine);
    engine.close().unwrap();
    let mut random = Random(1);

    for _ in 0..150 {
        disks.index.damage("index.redb", |file| match random.below(4) {
            0 => file.truncate(random.below(file.len() as u64) as usize),
            1 => file.fill(0),
            _ => {
                let start = random.below(file.len() as u64) as usize;
                let end = (start + random.below(3000) as usize).min(file.len());
                file[start..end].copy_from_slice(&random.bytes(end - start));
            }
        });

        let engine = disks.open();
        check(&engine, &blobs);
        assert_eq!(engine.list(None, 100).unwrap().len(), blobs.len());
        engine.close().unwrap();
    }
}

#[test]
fn should_rebuild_an_index_from_other_moment() {
    let mut disks = Disks::new();
    let engine = disks.open();
    let old = fill(&engine);
    engine.close().unwrap();
    // A backup of the index
    let backup = disks.index.restart(&mut Random(1), Power::new(None, None));

    let engine = disks.open();
    let new = store(&engine, &Random(100).bytes(100_000));

    for (id, _) in &old[..30] {
        engine.delete(*id).unwrap();
    }

    engine.maintain().unwrap();
    engine.close().unwrap();
    disks.index = backup;

    let engine = disks.open();
    check(&engine, &old[30..]);
    assert!(read_all(&engine, new).unwrap() == Random(100).bytes(100_000));
    assert_eq!(engine.list(None, 100).unwrap().len(), 11);
}

#[test]
fn should_not_trust_records_inside_of_a_content() {
    let mut disks = Disks::new();
    let engine = disks.open();
    let secret = store(&engine, &Random(1).bytes(3_000));
    drop(engine);
    // Somebody uploads a whole container as a file, with a valid manifest and chunks
    let container = disks.containers.names().remove(0);
    let mut stolen = Vec::new();
    disks.containers.damage(&container, |file| stolen = file.clone());
    // And the disk damages the header of its record, so the engine has to look for the next one
    disks.containers = disk();
    disks.index = disk();
    let engine = disks.open();
    let id = store(&engine, &stolen);
    drop(engine);
    disks.containers.damage(&container, |file| file[64..128].fill(0));
    disks.index = disk();

    let engine = disks.open();
    assert!(matches!(engine.info(secret), Err(EngineError::BlobNotFound(_))));
    assert_eq!(engine.list(None, 10).unwrap(), [id]);
}

#[test]
fn should_reject_wrong_options() {
    let wrong = [
        EngineOptions {
            container_size: 1000,
            ..small_options()
        },
        EngineOptions {
            chunk_minimum: 8192,
            ..small_options()
        },
        EngineOptions {
            compression_level: 50,
            ..small_options()
        },
        EngineOptions {
            max_size: Some(1000),
            ..small_options()
        },
    ];

    for options in wrong {
        let result = Engine::open_in(Arc::new(disk()), Arc::new(disk()), options);
        assert!(matches!(result, Err(EngineError::InvalidOptions(_))));
    }
}
