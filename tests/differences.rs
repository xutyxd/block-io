//! Chunks that look like others are saved as the difference with them

mod common;

use std::io::Read;
use std::sync::Arc;

use block_io::{BlobId, Engine, EngineError, EngineOptions, UploadOptions};
use common::{Power, Random, SimulatedDisk, read_all, small_options, store};

const SIZE: usize = 60_000;

struct Disks {
    containers: SimulatedDisk,
    index: SimulatedDisk,
}

impl Disks {
    fn new() -> Disks {
        Disks {
            containers: SimulatedDisk::new(Power::new(None, None)),
            index: SimulatedDisk::new(Power::new(None, None)),
        }
    }

    fn open(&self) -> Engine {
        let containers = Arc::new(self.containers.clone());

        Engine::open_in(containers, Arc::new(self.index.clone()), small_options()).unwrap()
    }

    fn lose_index(&mut self) {
        self.index = SimulatedDisk::new(Power::new(None, None));
    }
}

/// Versions of a file: each one changes something in every part of the previous one
fn versions(count: usize) -> Vec<Vec<u8>> {
    let mut random = Random(1);
    let mut versions = vec![random.bytes(SIZE)];

    while versions.len() < count {
        let last = versions.last().unwrap();
        let changed = last.chunks(1500).flat_map(|part| random.change(part)).collect();
        versions.push(changed);
    }

    versions
}

fn upload(engine: &Engine, content: &[u8], max_chain: usize) -> BlobId {
    let options = UploadOptions {
        max_chain,
        ..UploadOptions::default()
    };
    let mut writer = engine.create(options).unwrap();
    writer.write(content).unwrap();

    writer.commit(Vec::new()).unwrap().id
}

fn check(engine: &Engine, blobs: &[(BlobId, Vec<u8>)]) {
    for (number, (id, content)) in blobs.iter().enumerate() {
        assert!(read_all(engine, *id).unwrap() == *content, "version {number}");
    }

    let report = engine.verify().unwrap();
    assert!(report.is_fine(), "{report:?}");
}

#[test]
fn should_save_only_what_changes() {
    let disks = Disks::new();
    let engine = disks.open();
    let versions = versions(10);
    let blobs: Vec<_> = versions
        .iter()
        .map(|content| (store(&engine, content), content.clone()))
        .collect();
    let size = engine.stats().unwrap().alive_size;

    check(&engine, &blobs);
    assert!(size < 5 * SIZE as u64, "{size}");
    assert!(engine.verify().unwrap().differences > 100);
    // The same without differences
    let complete = Disks::new().open();

    for content in &versions {
        upload(&complete, content, 0);
    }

    assert!(complete.stats().unwrap().alive_size > 9 * SIZE as u64);
    assert_eq!(complete.verify().unwrap().differences, 0);
}

#[test]
fn should_find_similar_chunks_after_opening_again() {
    for has_index in [true, false] {
        let mut disks = Disks::new();
        let versions = versions(2);
        let engine = disks.open();
        let first = store(&engine, &versions[0]);
        engine.close().unwrap();

        if !has_index {
            disks.lose_index();
        }

        let engine = disks.open();
        let before = engine.stats().unwrap().alive_size;
        let second = store(&engine, &versions[1]);
        let added = engine.stats().unwrap().alive_size - before;

        assert!(added < SIZE as u64 / 3, "{added}, index {has_index}");
        check(&engine, &[(first, versions[0].clone()), (second, versions[1].clone())]);
    }
}

#[test]
fn should_respect_the_longest_chain() {
    let versions = versions(12);

    for max_chain in [0, 1, 2, 5, 32] {
        let engine = Disks::new().open();
        let blobs: Vec<_> = versions
            .iter()
            .map(|content| (upload(&engine, content, max_chain), content.clone()))
            .collect();
        check(&engine, &blobs);
        let longest = engine.verify().unwrap().longest_chain;

        assert!(longest <= max_chain, "{longest} of {max_chain}");
        // All of it is used
        assert!(longest >= max_chain.min(8), "{longest} of {max_chain}");
    }
}

#[test]
fn should_reject_a_chain_that_is_too_long() {
    let options = UploadOptions {
        max_chain: 33,
        ..UploadOptions::default()
    };
    let result = Disks::new().open().create(options);

    assert!(matches!(result.err(), Some(EngineError::InvalidOptions(_))));
}

#[test]
fn should_keep_what_a_difference_needs() {
    for max_chain in [1, 6] {
        let mut disks = Disks::new();
        let engine = disks.open();
        let mut blobs: Vec<_> = versions(8)
            .into_iter()
            .map(|content| (upload(&engine, &content, max_chain), content))
            .collect();
        // The oldest ones have what the others need
        while !blobs.is_empty() {
            let (id, _) = blobs.remove(0);
            engine.delete(id).unwrap();
            engine.maintain().unwrap();
            check(&engine, &blobs);
        }
        // And without the others, it is not needed anymore
        let stats = engine.stats().unwrap();
        assert!(stats.disk_size < 100_000 && stats.alive_size < 5_000, "{stats:?}");
        engine.close().unwrap();
        disks.lose_index();
        assert_eq!(disks.open().stats().unwrap().alive_size, stats.alive_size);
    }
}

#[test]
fn should_finish_a_download_that_needs_others() {
    let engine = Disks::new().open();
    let versions = versions(6);
    let ids: Vec<_> = versions.iter().map(|content| upload(&engine, content, 5)).collect();
    let mut reader = engine.read(ids[5], None).unwrap();

    for id in ids {
        engine.delete(id).unwrap();
    }

    engine.maintain().unwrap();
    let mut read = Vec::new();
    reader.read_to_end(&mut read).unwrap();

    assert!(read == versions[5]);
}

#[test]
fn should_not_depend_on_the_long_chains_of_others() {
    let mut disks = Disks::new();
    let engine = disks.open();
    let versions = versions(8);
    let risky: Vec<_> = versions.iter().map(|content| upload(&engine, content, 7)).collect();
    assert!(engine.verify().unwrap().longest_chain >= 5);
    // The same content, but it is important now
    let mut important: Vec<_> = versions
        .iter()
        .rev()
        .map(|content| (upload(&engine, content, 1), content.clone()))
        .collect();
    assert_eq!(engine.verify().unwrap().longest_chain, 1);

    for id in risky {
        engine.delete(id).unwrap();
        engine.maintain().unwrap();
        check(&engine, &important);
    }

    important.push((upload(&engine, &versions[3], 0), versions[3].clone()));
    engine.close().unwrap();
    disks.lose_index();
    check(&disks.open(), &important);
}

#[test]
fn should_not_use_what_lost_its_base() {
    let disks = Disks::new();
    let engine = disks.open();
    let versions = versions(3);
    let first = store(&engine, &versions[0]);
    let second = store(&engine, &versions[1]);
    // The differences are garbage in the active container, so only what they need can be compacted
    let filler: Vec<_> = (10..14).map(|seed| store(&engine, &Random(seed).bytes(SIZE))).collect();
    engine.delete(second).unwrap();
    engine.delete(first).unwrap();
    engine.maintain().unwrap();

    let blobs = [&versions[1], &versions[2], &versions[0]].map(|content| (store(&engine, content), content.clone()));
    check(&engine, &blobs);

    for id in filler {
        engine.delete(id).unwrap();
    }

    engine.maintain().unwrap();
    check(&engine, &blobs);
}

#[test]
fn should_survive_a_cancelled_upload_with_the_base_of_others() {
    // The list of chunks has to fit in a container
    let options = EngineOptions {
        container_size: 1024 * 1024,
        ..small_options()
    };
    let disks = Disks::new();
    let engine = Engine::open_in(Arc::new(disks.containers), Arc::new(disks.index), options).unwrap();
    let versions = versions(2);
    // Enough to not wait in memory
    let start = |content: &[u8], seed: u64| {
        let content = [content, &Random(seed).bytes(5_000_000)].concat();
        let mut writer = engine.create(UploadOptions::default()).unwrap();
        writer.write(&content).unwrap();

        (writer, content)
    };
    let (first, _) = start(&versions[0], 5);
    // It needs chunks of the first one
    let (second, _) = start(&versions[1], 6);
    drop(first);
    engine.maintain().unwrap();
    // It uses the differences of the second one, that nobody has confirmed
    let (third, content) = start(&versions[1], 7);
    drop(second);
    assert!(engine.maintain().unwrap().compacted_containers > 0);
    let id = third.commit(Vec::new()).unwrap().id;

    check(&engine, &[(id, content)]);
    assert!(engine.verify().unwrap().differences > 10);
    engine.delete(id).unwrap();
    engine.maintain().unwrap();
    assert!(engine.stats().unwrap().alive_size < 20_000);
}

#[test]
fn should_notice_a_damaged_base_and_repair_it() {
    let mut disks = Disks::new();
    let engine = disks.open();
    let versions = versions(4);
    let blobs: Vec<_> = versions
        .iter()
        .map(|content| (upload(&engine, content, 3), content.clone()))
        .collect();
    // Some bytes of the first version, that is saved as it is
    let first = disks.containers.names().remove(0);
    let positions = (1_000..25_000).step_by(3_000);
    disks.containers.damage(&first, |file| {
        for position in positions.clone() {
            let original = &versions[0][position..position + 32];
            let found = file.windows(32).position(|bytes| bytes == original);
            file[found.unwrap() + 5] ^= 1;
        }
    });

    let report = engine.verify().unwrap();
    assert!((2..=8).contains(&report.damaged_chunks.len()), "{report:?}");
    assert!(report.damaged_blobs.len() > 1, "{report:?}");

    for (id, content) in &blobs {
        match read_all(&engine, *id) {
            Ok(read) => assert!(read == *content),
            Err(error) => assert!(matches!(error, EngineError::ChunkDamaged(_)), "{error}"),
        }
    }
    // Something new can not depend on it
    let new = Random(9).change(&versions[1]);
    let mut all = blobs.clone();
    all.push((upload(&engine, &new, 3), new.clone()));
    assert!(read_all(&engine, all[4].0).unwrap() == new);
    // Uploading the first one again repairs everything
    store(&engine, &versions[0]);
    check(&engine, &all);
    engine.close().unwrap();
    disks.lose_index();
    check(&disks.open(), &all);
}

#[test]
fn should_prefer_a_difference_to_a_damaged_copy() {
    let mut disks = Disks::new();
    let mut random = Random(1);
    let base = random.bytes(8_000);
    let changed: Vec<u8> = base.chunks(1500).flat_map(|part| random.change(part)).collect();
    let engine = disks.open();
    let first = store(&engine, &base);
    // This upload is going to be cut
    let options = UploadOptions {
        max_chain: 0,
        ..UploadOptions::default()
    };
    let mut writer = engine.create(options).unwrap();
    writer.write(&changed).unwrap();
    let cut = writer.commit(b"this was cut".to_vec()).unwrap().id;
    let other = store(&engine, b"something after it");
    drop(engine);
    // The power went before confirming it: its chunks and its manifest arrived to the disk only in part
    let is_new = |part: &&[u8]| !base.windows(part.len()).any(|bytes| bytes == *part);
    let mut damaged: Vec<&[u8]> = changed.chunks(32).filter(is_new).collect();
    damaged.push(b"this was cut");

    disks.containers.damage("0000000001.bio", |file| {
        for part in damaged {
            let position = file.windows(part.len()).position(|bytes| bytes == part).unwrap();
            file[position] ^= 1;
        }
    });
    disks.lose_index();
    // Now it is uploaded well, as the difference with the first one
    let engine = disks.open();
    assert!(matches!(engine.info(cut), Err(EngineError::BlobNotFound(_))));
    let second = upload(&engine, &changed, 1);
    assert!(engine.verify().unwrap().differences > 0);
    // Fill the container: the content of the full ones is not checked again when they are read
    let last = random.bytes(SIZE);
    let last = (store(&engine, &last), last);
    engine.close().unwrap();
    disks.lose_index();

    let other = (other, b"something after it".to_vec());
    check(&disks.open(), &[(first, base), (second, changed), other, last]);
}
