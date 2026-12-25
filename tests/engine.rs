//! Normal use of the engine, on a real disk

mod common;

use std::fs;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use block_io::disk::Disk;
use block_io::{Deduplication, Engine, EngineError, EngineOptions, UploadOptions};
use common::{Power, Random, SimulatedDisk, read_all, small_options, store};
use tempfile::TempDir;

fn open(folder: &TempDir) -> Engine {
    Engine::open(folder.path(), small_options()).unwrap()
}

#[test]
fn should_keep_the_blobs_after_closing() {
    let folder = TempDir::new().unwrap();
    let content = Random(1).bytes(100_000);
    let engine = open(&folder);
    let info = engine
        .store(&mut content.as_slice(), b"photos/cat.jpg".to_vec())
        .unwrap();
    engine.close().unwrap();

    let engine = open(&folder);

    assert_eq!(read_all(&engine, info.id).unwrap(), content);
    assert_eq!(engine.info(info.id).unwrap(), info);
    assert_eq!((info.size, info.metadata), (100_000, b"photos/cat.jpg".to_vec()));
    // Nothing had to be recovered
    assert_eq!(engine.recovery(), &Default::default());
}

#[test]
fn should_keep_the_blobs_without_closing() {
    let folder = TempDir::new().unwrap();
    let content = Random(1).bytes(100_000);
    let engine = open(&folder);
    let id = store(&engine, &content);
    drop(engine);

    assert_eq!(read_all(&open(&folder), id).unwrap(), content);
}

#[test]
fn should_store_an_empty_blob() {
    let folder = TempDir::new().unwrap();
    let engine = open(&folder);
    let id = store(&engine, &[]);

    assert_eq!(read_all(&engine, id).unwrap(), []);
    assert!(engine.read(id, Some(0..0)).unwrap().next_piece().unwrap().is_none());
}

#[test]
fn should_read_any_range() {
    let folder = TempDir::new().unwrap();
    let engine = open(&folder);
    let content = Random(1).bytes(40_000);
    let id = store(&engine, &content);
    let mut random = Random(2);

    for _ in 0..2_000 {
        let start = random.below(40_001);
        let end = start + random.below(40_001 - start);
        let mut read = Vec::new();
        let mut reader = engine.read(id, Some(start..end)).unwrap();
        reader.read_to_end(&mut read).unwrap();

        assert!(read == content[start as usize..end as usize], "{start}..{end}");
    }

    #[allow(clippy::reversed_empty_ranges)]
    for range in [0..40_001, 40_001..40_001, 10..5] {
        let result = engine.read(id, Some(range.clone()));
        assert!(matches!(result, Err(EngineError::InvalidRange)), "{range:?}");
    }
}

#[test]
fn should_keep_the_order_of_repeated_chunks() {
    let folder = TempDir::new().unwrap();
    let engine = open(&folder);
    let mut random = Random(1);
    // Parts with the size of a chunk
    let (a, b) = (random.bytes(4096), random.bytes(4096));
    let content = [a.clone(), b, a.clone(), a].concat();
    let options = UploadOptions {
        deduplication: Deduplication::File,
        ..UploadOptions::default()
    };
    let mut writer = engine.create(options).unwrap();
    writer.write(&content).unwrap();
    let id = writer.commit(Vec::new()).unwrap().id;

    assert!(read_all(&engine, id).unwrap() == content);
    assert_eq!(engine.stats().unwrap().chunks, 2);
}

#[test]
fn should_store_the_same_content_once() {
    let folder = TempDir::new().unwrap();
    let engine = open(&folder);
    let content = Random(1).bytes(200_000);
    let first = store(&engine, &content);
    let alive = engine.stats().unwrap().alive_size;
    let second = store(&engine, &content);
    let stats = engine.stats().unwrap();

    assert!(stats.alive_size - alive < 10_000);
    assert_eq!((stats.blobs, stats.blobs_size), (2, 400_000));
    // Deleting one can not break the other
    engine.delete(first).unwrap();
    engine.maintain().unwrap();

    assert!(read_all(&engine, second).unwrap() == content);
    assert!(matches!(engine.delete(first), Err(EngineError::BlobNotFound(_))));
}

#[test]
fn should_recover_the_space_of_deleted_blobs() {
    let folder = TempDir::new().unwrap();
    let engine = open(&folder);
    let mut random = Random(1);
    let ids: Vec<_> = (0..50).map(|_| store(&engine, &random.bytes(20_000))).collect();
    let kept = store(&engine, b"kept");
    let full = engine.stats().unwrap().disk_size;

    for id in ids {
        engine.delete(id).unwrap();
    }

    let report = engine.maintain().unwrap();
    let stats = engine.stats().unwrap();
    let files = std::fs::read_dir(folder.path().join("containers")).unwrap();
    let on_disk: u64 = files.map(|file| file.unwrap().metadata().unwrap().len()).sum();

    assert!(
        full > 1_000_000 && stats.disk_size < 100_000,
        "from {full} to {}",
        stats.disk_size
    );
    assert!(report.freed_size > 900_000);
    assert_eq!(on_disk, stats.disk_size);
    assert_eq!(read_all(&engine, kept).unwrap(), b"kept");
    // Nothing else to do
    assert_eq!(engine.maintain().unwrap(), Default::default());
}

#[test]
fn should_keep_compacted_containers_for_a_while() {
    let folder = TempDir::new().unwrap();
    let options = EngineOptions {
        retired_time: Duration::from_secs(3600),
        ..small_options()
    };
    let engine = Engine::open(folder.path(), options).unwrap();
    let id = store(&engine, &Random(1).bytes(200_000));
    engine.delete(id).unwrap();
    let report = engine.maintain().unwrap();

    assert!(report.compacted_containers > 0);
    assert_eq!(report.removed_containers, 0);
}

#[test]
fn should_forget_a_cancelled_upload() {
    let folder = TempDir::new().unwrap();
    let engine = open(&folder);
    let mut writer = engine.create(UploadOptions::default()).unwrap();
    writer.write(&Random(1).bytes(5_000_000)).unwrap();
    // While it is uploading, its chunks are not garbage
    assert_eq!(engine.maintain().unwrap().compacted_containers, 0);

    drop(writer);
    engine.maintain().unwrap();
    let stats = engine.stats().unwrap();

    assert!(stats.disk_size < 200_000, "{}", stats.disk_size);
    assert_eq!(engine.list(None, 10).unwrap(), []);
}

#[test]
fn should_finish_an_upload_after_a_compaction() {
    let folder = TempDir::new().unwrap();
    // The list of chunks has to fit in a container
    let options = EngineOptions {
        container_size: 1024 * 1024,
        ..small_options()
    };
    let engine = Engine::open(folder.path(), options).unwrap();
    let mut random = Random(1);
    let mut content = Vec::new();
    let mut writer = engine.create(UploadOptions::default()).unwrap();

    for _ in 0..3 {
        // Garbage in the same containers
        let garbage = random.bytes(4_200_000);
        let part = random.bytes(4_200_000);
        let id = store(&engine, &garbage);
        writer.write(&part).unwrap();
        content.extend(part);
        engine.delete(id).unwrap();
        assert!(engine.maintain().unwrap().compacted_containers > 0);
    }

    let id = writer.commit(Vec::new()).unwrap().id;

    assert!(read_all(&engine, id).unwrap() == content);
    assert!(engine.verify().unwrap().is_fine());
}

#[test]
fn should_finish_a_download_of_a_deleted_blob() {
    let folder = TempDir::new().unwrap();
    let engine = open(&folder);
    let content = Random(1).bytes(300_000);
    let id = store(&engine, &content);
    let mut reader = engine.read(id, None).unwrap();
    let mut read = reader.next_piece().unwrap().unwrap();
    engine.delete(id).unwrap();
    engine.maintain().unwrap();
    reader.read_to_end(&mut read).unwrap();

    assert!(read == content);
    // Now nobody needs it
    drop(reader);
    engine.maintain().unwrap();
    assert!(engine.stats().unwrap().disk_size < 100_000);
}

#[test]
fn should_join_blobs_without_copying_them() {
    let folder = TempDir::new().unwrap();
    let engine = open(&folder);
    let parts: Vec<_> = (0..5).map(|seed| Random(seed).bytes(50_000)).collect();
    let ids: Vec<_> = parts.iter().map(|part| store(&engine, part)).collect();
    let before = engine.stats().unwrap().alive_size;
    let joined = engine.join(&ids, b"joined".to_vec()).unwrap();

    assert!(engine.stats().unwrap().alive_size - before < 20_000);
    assert_eq!(joined.size, 250_000);

    for id in ids {
        engine.delete(id).unwrap();
    }

    engine.maintain().unwrap();
    assert!(read_all(&engine, joined.id).unwrap() == parts.concat());
    // A part that does not exist does not create anything
    assert!(
        engine
            .join(&[joined.id, block_io::BlobId([0; 16])], Vec::new())
            .is_err()
    );
    assert_eq!(engine.list(None, 10).unwrap(), [joined.id]);
}

#[test]
fn should_list_by_pages() {
    let folder = TempDir::new().unwrap();
    let engine = open(&folder);
    let mut ids: Vec<_> = (0..25).map(|seed| store(&engine, &Random(seed).bytes(10))).collect();
    engine.delete(ids.pop().unwrap()).unwrap();
    ids.sort();

    let mut listed = Vec::new();

    loop {
        let page = engine.list(listed.last().copied(), 7).unwrap();

        if page.is_empty() {
            break;
        }

        listed.extend(page);
    }

    assert_eq!(listed, ids);
}

#[test]
fn should_clean_a_full_engine() {
    let folder = TempDir::new().unwrap();
    let max_size = 10 * 32 * 1024;
    let options = EngineOptions {
        max_size: Some(max_size),
        ..small_options()
    };
    let engine = Engine::open(folder.path(), options).unwrap();
    let mut random = Random(1);
    let mut blobs = Vec::new();

    let error = loop {
        let content = random.bytes(10_000);

        match engine.store(&mut content.as_slice(), Vec::new()) {
            Ok(info) => blobs.push((info.id, content)),
            Err(error) => break error,
        }
    };

    assert!(matches!(error, EngineError::NoSpace));
    assert!(blobs.len() > 15 && engine.stats().unwrap().disk_size <= max_size);
    // Everything else still works
    for (id, _) in blobs.drain(..10) {
        engine.delete(id).unwrap();
    }

    engine.maintain().unwrap();
    assert!(engine.stats().unwrap().disk_size <= max_size);
    store(&engine, &random.bytes(50_000));

    for (id, content) in blobs {
        assert!(read_all(&engine, id).unwrap() == content);
    }
}

#[test]
fn should_never_fill_the_disk() {
    let container = small_options().container_size;
    // Without a maximum size, only the disk itself can stop it
    let disk = SimulatedDisk::new(Power::new(None, None)).with_capacity(40 * container);
    let index = SimulatedDisk::new(Power::new(None, None));
    let engine = Engine::open_in(Arc::new(disk.clone()), Arc::new(index), small_options()).unwrap();
    let mut random = Random(1);
    let mut blobs = Vec::new();

    for _ in 0..3 {
        let error = loop {
            let content = random.bytes(10_000);

            match engine.store(&mut content.as_slice(), Vec::new()) {
                Ok(info) => blobs.push((info.id, content)),
                Err(error) => break error,
            }
        };

        // It rejects the upload, but it is not broken: deleting makes room again
        assert!(matches!(error, EngineError::NoSpace) && !engine.is_read_only());
        assert!(disk.free_size().unwrap() >= container && blobs.len() > 80);

        for (id, _) in blobs.drain(..30) {
            engine.delete(id).unwrap();
        }

        engine.maintain().unwrap();
        assert!(disk.free_size().unwrap() >= container);
    }

    for (id, content) in blobs {
        assert!(read_all(&engine, id).unwrap() == content);
    }
}

#[test]
fn should_reject_a_folder_in_use() {
    let folder = TempDir::new().unwrap();
    let _engine = open(&folder);
    let result = Engine::open(folder.path(), small_options());

    assert!(matches!(result, Err(EngineError::AlreadyOpen)));
}

#[test]
fn should_reject_a_manifest_larger_than_a_container() {
    let folder = TempDir::new().unwrap();
    let engine = open(&folder);
    let result = engine.store(&mut [1].as_slice(), vec![0; 40_000]);

    assert!(matches!(result, Err(EngineError::BlobTooLarge)));
    store(&engine, b"it still works");
}

#[test]
fn should_work_with_many_threads() {
    let folder = TempDir::new().unwrap();
    let engine = open(&folder);
    let is_finished = AtomicBool::new(false);

    thread::scope(|scope| {
        let workers: Vec<_> = (0..6)
            .map(|number| {
                let engine = &engine;

                scope.spawn(move || {
                    let mut random = Random(number);
                    let mut blobs = Vec::new();

                    for _ in 0..80 {
                        // All of them upload the same contents
                        let mut content = Random(random.below(10)).bytes(30_000);

                        if random.below(2) == 0 {
                            content = random.change(&content);
                        }

                        blobs.push((store(engine, &content), content));

                        if random.below(3) > 0 {
                            let position = random.below(blobs.len() as u64) as usize;
                            let (id, content) = blobs.swap_remove(position);
                            assert!(read_all(engine, id).unwrap() == content);
                            engine.delete(id).unwrap();
                        }
                    }

                    for (id, content) in blobs {
                        assert!(read_all(engine, id).unwrap() == content);
                    }
                })
            })
            .collect();

        scope.spawn(|| {
            while !is_finished.load(Ordering::Relaxed) {
                engine.maintain().unwrap();
                engine.verify().unwrap();
            }
        });

        let results: Vec<_> = workers.into_iter().map(|worker| worker.join()).collect();
        is_finished.store(true, Ordering::Relaxed);
        assert!(results.iter().all(|result| result.is_ok()));
    });

    assert!(engine.verify().unwrap().is_fine());
}

#[test]
fn should_allow_copying_the_folder_while_it_is_used() {
    for round in 0..6 {
        let folder = TempDir::new().unwrap();
        let options = EngineOptions {
            retired_time: Duration::from_secs(3600),
            ..small_options()
        };
        let engine = Engine::open(folder.path(), options).unwrap();
        let mut random = Random(round);
        let mut blobs = Vec::new();
        let mut others = Vec::new();

        for _ in 0..30 {
            let content = random.bytes(10_000);
            blobs.push((store(&engine, &content), content));
            others.push(store(&engine, &random.bytes(10_000)));
        }

        let copy = TempDir::new().unwrap();
        let containers = copy.path().join("containers");
        fs::create_dir(&containers).unwrap();
        let is_finished = AtomicBool::new(false);
        let compacted = AtomicU64::new(0);

        thread::scope(|scope| {
            // Deleting the others leaves garbage, so the blobs are moved to other containers during the copy
            let worker = scope.spawn(|| {
                while !is_finished.load(Ordering::Relaxed) {
                    if let Some(id) = others.pop() {
                        engine.delete(id).unwrap();
                    }

                    let content = random.bytes(5_000);
                    others.insert(0, store(&engine, &content));
                    let report = engine.maintain().unwrap();
                    compacted.fetch_add(report.compacted_containers, Ordering::Relaxed);
                }
            });

            let mut files: Vec<_> = fs::read_dir(folder.path().join("containers"))
                .unwrap()
                .map(|file| file.unwrap().path())
                .collect();
            files.sort();
            // The order should not matter
            if round % 2 == 0 {
                files.reverse();
            }

            let mut results = Vec::new();

            for file in files {
                results.push(fs::copy(&file, containers.join(file.file_name().unwrap())));
                thread::sleep(Duration::from_millis(2));

                // The rest is copied after something was moved. With a slow disk, the copy could end before
                while compacted.load(Ordering::Relaxed) == 0 && !worker.is_finished() {
                    thread::sleep(Duration::from_millis(1));
                }
            }

            is_finished.store(true, Ordering::Relaxed);
            worker.join().unwrap();
            assert!(results.iter().all(|result| result.is_ok()));
        });

        // What was uploaded meanwhile can be missing, but not what was there before
        let restored = open(&copy);

        for (id, content) in blobs {
            assert!(read_all(&restored, id).unwrap() == content, "round {round}");
        }
    }
}

#[test]
fn should_know_where_every_byte_of_the_disk_goes() {
    let folder = TempDir::new().unwrap();
    let options = EngineOptions {
        retired_time: Duration::from_secs(3600),
        ..small_options()
    };
    let engine = Engine::open(folder.path(), options).unwrap();
    let mut random = Random(1);
    let mut ids: Vec<_> = (0..40).map(|_| store(&engine, &random.bytes(20_000))).collect();
    let check = |name: &str| {
        let stats = engine.stats().unwrap();
        let parts = stats.alive_size + stats.garbage_size + stats.retired_size + stats.reserved_size;
        let files = fs::read_dir(folder.path().join("containers")).unwrap();
        let on_disk: u64 = files.map(|file| file.unwrap().metadata().unwrap().len()).sum();
        assert_eq!((parts, on_disk), (stats.disk_size, stats.disk_size), "{name}");

        stats
    };

    let full = check("full");
    assert!(full.alive_size > 800_000 && full.garbage_size < 50_000, "{full:?}");

    for id in ids.drain(..30) {
        engine.delete(id).unwrap();
    }

    let deleted = check("deleted");
    assert!(
        deleted.garbage_size > 600_000 && deleted.retired_size == 0,
        "{deleted:?}"
    );

    engine.maintain().unwrap();
    let compacted = check("compacted");
    assert!(
        compacted.garbage_size < 100_000 && compacted.retired_size > 600_000,
        "{compacted:?}"
    );
    assert!(engine.index_size().unwrap() > 0);
}

#[test]
fn should_count_what_happens_with_the_chunks() {
    let folder = TempDir::new().unwrap();
    let engine = open(&folder);
    let mut random = Random(1);
    let content = random.bytes(100_000);
    store(&engine, &content);
    let first = engine.activity();

    assert_eq!((first.repeated_chunks, first.difference_chunks), (0, 0));
    assert!(first.complete_chunks > 50 && first.received_size == 100_000 && first.written_size > 100_000);
    assert!(first.syncs >= 2 && !first.sync_time.is_zero());

    store(&engine, &content);
    let second = engine.activity();

    assert_eq!(second.repeated_chunks, first.complete_chunks);
    assert_eq!(
        (second.received_size, second.written_size),
        (200_000, first.written_size)
    );

    store(&engine, &random.change(&content));
    assert!(engine.activity().difference_chunks > 0);
    assert!(!engine.is_read_only());
}
