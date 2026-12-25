//! Cuts the power in every operation of the disk, and checks that nothing confirmed is lost

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use block_io::{BlobId, Deduplication, Engine, EngineError, EngineOptions, UploadOptions};
use common::{Power, Random, SimulatedDisk, read_all, small_options, store};

const STEPS: u64 = 70;
/// The longest chain of differences of these tests
const MAX_CHAIN: usize = 4;

/// How many differences were checked, to know if these tests are useful
static DIFFERENCES: AtomicU64 = AtomicU64::new(0);

/// What the engine confirmed, so it can not be lost
#[derive(Default, Clone)]
struct Confirmed {
    blobs: BTreeMap<BlobId, Vec<u8>>,
    deleted: BTreeSet<BlobId>,
    /// The power went while deleting it: both results are right
    uncertain: BTreeSet<BlobId>,
}

struct Disks {
    containers: SimulatedDisk,
    index: SimulatedDisk,
}

impl Disks {
    fn new(power: &Arc<Power>) -> Disks {
        Disks {
            containers: SimulatedDisk::new(power.clone()),
            index: SimulatedDisk::new(power.clone()),
        }
    }

    fn restart(&self, random: &mut Random, power: &Arc<Power>) -> Disks {
        Disks {
            containers: self.containers.restart(random, power.clone()),
            index: self.index.restart(random, power.clone()),
        }
    }

    fn open(&self, options: &EngineOptions) -> Result<Engine, EngineError> {
        let containers = Arc::new(self.containers.clone());

        Engine::open_in(containers, Arc::new(self.index.clone()), options.clone())
    }
}

/// Content that shares parts with the others
fn content(random: &mut Random) -> Vec<u8> {
    let mut content = Vec::new();

    for _ in 0..random.below(4) {
        // Few different parts, so they are repeated
        let mut part = Random(random.below(12));
        let size = 500 + part.below(5000) as usize;

        if part.below(3) == 0 {
            content.extend(b"text that can be compressed ".repeat(size / 28));
        } else {
            content.extend(part.bytes(size));
        }
        // Many times it is only similar
        if random.below(2) == 0 {
            content = random.change(&content);
        }
    }

    content
}

fn upload(engine: &Engine, content: &[u8], random: &mut Random) -> Result<BlobId, EngineError> {
    let options = UploadOptions {
        deduplication: [Deduplication::Chunks, Deduplication::File][random.below(2) as usize],
        max_chain: [0, 1, 1, MAX_CHAIN][random.below(4) as usize],
    };
    let mut writer = engine.create(options)?;

    for bytes in content.chunks(1500) {
        writer.write(bytes)?;
    }

    Ok(writer.commit(b"metadata".to_vec())?.id)
}

fn choose(confirmed: &Confirmed, random: &mut Random) -> Option<BlobId> {
    if confirmed.blobs.is_empty() {
        return None;
    }

    let position = random.below(confirmed.blobs.len() as u64) as usize;

    confirmed.blobs.keys().nth(position).copied()
}

/// Does something with the engine, and remembers it only if it was confirmed
fn step(engine: &Engine, confirmed: &mut Confirmed, random: &mut Random) -> Result<(), EngineError> {
    match random.below(20) {
        0..=10 => {
            let content = content(random);
            let id = upload(engine, &content, random)?;
            confirmed.blobs.insert(id, content);
        }
        11..=16 => {
            let Some(id) = choose(confirmed, random) else {
                return Ok(());
            };

            let content = confirmed.blobs.remove(&id).unwrap();

            if let Err(error) = engine.delete(id) {
                confirmed.uncertain.insert(id);
                // The content is needed to check it if it is still there
                confirmed.blobs.insert(id, content);

                return Err(error);
            }

            confirmed.deleted.insert(id);
        }
        17 => {
            let (Some(first), Some(second)) = (choose(confirmed, random), choose(confirmed, random)) else {
                return Ok(());
            };

            let id = engine.join(&[first, second, first], Vec::new())?.id;
            let parts = [first, second, first].map(|part| confirmed.blobs[&part].clone());
            confirmed.blobs.insert(id, parts.concat());
        }
        18 => {
            engine.maintain()?;
        }
        _ => {
            engine.stats()?;
            let ids = engine.list(None, usize::MAX)?;
            assert!(
                confirmed
                    .blobs
                    .keys()
                    .all(|id| ids.contains(id) || confirmed.uncertain.contains(id))
            );
        }
    }

    Ok(())
}

/// Checks that everything confirmed is there, and forgets what was uncertain
fn check(engine: &Engine, confirmed: &mut Confirmed, not_confirmed: usize, context: &str) {
    for id in take_uncertain(confirmed) {
        match read_all(engine, id) {
            Ok(content) => assert!(content == confirmed.blobs[&id], "{context}: {id} changed"),
            Err(EngineError::BlobNotFound(_)) => {
                confirmed.blobs.remove(&id);
                confirmed.deleted.insert(id);
            }
            Err(error) => panic!("{context}: {id}: {error}"),
        }
    }

    for (id, content) in &confirmed.blobs {
        match read_all(engine, *id) {
            Ok(read) => assert!(read == *content, "{context}: {id} changed"),
            Err(error) => panic!("{context}: {id} was confirmed: {error}"),
        }
    }

    for id in &confirmed.deleted {
        let result = engine.info(*id);
        assert!(
            matches!(result, Err(EngineError::BlobNotFound(_))),
            "{context}: {id} came back"
        );
    }

    let ids = engine.list(None, usize::MAX).unwrap();
    let extra: Vec<&BlobId> = ids.iter().filter(|id| !confirmed.blobs.contains_key(id)).collect();
    assert!(extra.len() <= not_confirmed, "{context}: {} unknown blobs", extra.len());

    let report = engine.verify().unwrap();
    assert!(report.is_fine(), "{context}: {report:?}");
    assert!(report.longest_chain <= MAX_CHAIN, "{context}: {report:?}");
    DIFFERENCES.fetch_add(report.differences, Ordering::Relaxed);
    assert_eq!(engine.stats().unwrap().blobs, ids.len() as u64, "{context}");
    assert_eq!(engine.recovery().damaged_records, 0, "{context}");
    assert!(engine.recovery().damaged_containers.is_empty(), "{context}");
}

fn take_uncertain(confirmed: &mut Confirmed) -> BTreeSet<BlobId> {
    std::mem::take(&mut confirmed.uncertain)
}

/// Works until the power goes. If only an operation fails, it continues: what is confirmed later must also be safe
fn work(disks: &Disks, power: &Power, options: &EngineOptions, confirmed: &mut Confirmed, seed: u64) {
    let mut random = Random(seed);
    let mut engine = disks.open(options).ok();
    let mut failures = 0;

    for number in 0..STEPS {
        if power.is_off() {
            return;
        }

        if let Some(engine) = &engine {
            failures += step(engine, confirmed, &mut random).is_err() as u32;
        }
        // Sometimes it is closed and opened again. After some failures, somebody restarts the process
        if number % 25 == 24 || failures == 3 || engine.is_none() {
            let _ = engine.map(|engine| engine.close());
            engine = disks.open(options).ok();
            failures = 0;
        }
    }
}

/// Creates the index again from the containers: it must be the same
fn check_rebuilt_index(disks: &Disks, options: &EngineOptions, confirmed: &mut Confirmed, context: &str) {
    let engine = disks.open(options).unwrap();
    let expected = (engine.list(None, usize::MAX).unwrap(), engine.stats().unwrap());
    engine.close().unwrap();

    let without_index = Disks {
        containers: disks.containers.clone(),
        index: SimulatedDisk::new(Power::new(None, None)),
    };
    let engine = without_index.open(options).unwrap();
    check(&engine, confirmed, usize::MAX, context);

    let stats = engine.stats().unwrap();
    assert!(engine.recovery().index_rebuilt, "{context}");
    assert_eq!(engine.list(None, usize::MAX).unwrap(), expected.0, "{context}");
    assert_eq!(stats.blobs_size, expected.1.blobs_size, "{context}");
    assert_eq!(stats.alive_size, expected.1.alive_size, "{context}");
}

/// Works with a problem in one operation, and checks everything after it
fn check_problem(seed: u64, problem: u64, is_cut: bool, options: &EngineOptions) {
    let context = format!("seed {seed}, problem in {problem}, cut {is_cut}");
    let power = if is_cut {
        Power::new(Some(problem), None)
    } else {
        Power::new(None, Some(problem))
    };
    let mut disks = Disks::new(&power);
    let mut confirmed = Confirmed::default();
    work(&disks, &power, options, &mut confirmed, seed);

    let mut random = Random(problem ^ (seed << 32));
    // The power also goes while recovering, sometimes twice
    for _ in 0..random.below(3) {
        let power = Power::new(Some(1 + random.below(60)), None);
        disks = disks.restart(&mut random, &power);
        let _ = disks.open(options);
    }

    let power = Power::new(None, None);
    let disks = disks.restart(&mut random, &power);
    let engine = disks.open(options).unwrap_or_else(|error| panic!("{context}: {error}"));
    check(&engine, &mut confirmed, 1, &context);
    // It must work as if nothing had happened
    for _ in 0..15 {
        step(&engine, &mut confirmed, &mut random).unwrap_or_else(|error| panic!("{context}: {error}"));
    }

    check(&engine, &mut confirmed, 1, &context);
    engine.close().unwrap();
    check_rebuilt_index(&disks, options, &mut confirmed, &context);
}

/// Tries every operation, until one that is after the end of the work
fn check_every_operation(seeds: std::ops::Range<u64>, is_cut: bool, options: EngineOptions) {
    let checked = AtomicU64::new(0);

    for seed in seeds {
        // Know how many operations there are
        let power = Power::new(None, None);
        work(&Disks::new(&power), &power, &options, &mut Confirmed::default(), seed);
        let total = power.operations();
        let next = AtomicU64::new(1);

        thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    loop {
                        let problem = next.fetch_add(1, Ordering::Relaxed);

                        if problem > total {
                            return;
                        }

                        check_problem(seed, problem, is_cut, &options);
                        checked.fetch_add(1, Ordering::Relaxed);
                    }
                });
            }
        });
    }

    println!(
        "{} problems checked, cut {is_cut}, {} differences read",
        checked.load(Ordering::Relaxed),
        DIFFERENCES.load(Ordering::Relaxed)
    );
    // Without them, the most delicate part would not be checked
    assert!(DIFFERENCES.load(Ordering::Relaxed) > 1000);
}

#[test]
fn should_survive_a_power_cut_in_every_operation() {
    check_every_operation(0..4, true, small_options());
}

#[test]
fn should_survive_a_power_cut_keeping_retired_containers() {
    let options = EngineOptions {
        retired_time: EngineOptions::default().retired_time,
        ..small_options()
    };

    check_every_operation(10..12, true, options);
}

#[test]
fn should_survive_a_failure_in_every_operation() {
    check_every_operation(20..23, false, small_options());
}

#[test]
fn should_not_reuse_chunks_of_an_upload_that_was_cut() {
    // The index is saved in the middle of the upload
    let options = EngineOptions {
        index_changes: 5,
        ..small_options()
    };
    let content = Random(1).bytes(60_000);

    for cut_at in 1..120 {
        for seed in 0..10 {
            let disks = Disks::new(&Power::new(Some(cut_at), None));

            if let Ok(engine) = disks.open(&options) {
                let _ = upload(&engine, &content, &mut Random(seed));
            }

            // Some of its chunks could be there. The same upload can only use the ones that are complete
            let disks = disks.restart(&mut Random(seed), &Power::new(None, None));
            let engine = disks.open(&options).unwrap();
            let id = upload(&engine, &content, &mut Random(seed)).unwrap();
            let read = read_all(&engine, id);
            assert!(read.is_ok_and(|read| read == content), "cut in {cut_at}, seed {seed}");
        }
    }
}

#[test]
fn should_not_compact_what_a_waiting_delete_freed() {
    for seed in 0..30 {
        let power = Power::new(None, None);
        let disks = Disks::new(&power);
        // Saving the index also syncs, and it would stop everything
        let options = EngineOptions {
            index_changes: 8192,
            ..small_options()
        };
        let engine = disks.open(&options).unwrap();
        let content = Random(1).bytes(28_000);
        // The second one only has its manifest, in a container that will not be compacted
        let first = store(&engine, &content);
        store(&engine, &Random(2).bytes(28_000));
        let second = store(&engine, &content);
        store(&engine, &Random(3).bytes(28_000));
        engine.delete(first).unwrap();

        thread::scope(|scope| {
            let deletion = thread::Builder::new().name(Power::HELD_THREAD.to_string());
            deletion.spawn_scoped(scope, || engine.delete(second)).unwrap();

            while engine.info(second).is_ok() {
                thread::yield_now();
            }

            // Its chunks are garbage now, but nobody confirmed the delete
            assert!(engine.maintain().unwrap().compacted_containers > 0);
            power.turn_off();
        });

        let disks = disks.restart(&mut Random(seed), &Power::new(None, None));
        let engine = disks.open(&small_options()).unwrap();

        match read_all(&engine, second) {
            Ok(read) => assert!(read == content, "seed {seed}"),
            Err(error) => assert!(matches!(error, EngineError::BlobNotFound(_)), "seed {seed}: {error}"),
        }
    }
}

#[test]
fn should_survive_a_power_cut_with_many_threads() {
    const THREADS: usize = 6;

    for seed in 0..150 {
        let mut random = Random(seed);
        let power = Power::new(Some(20 + random.below(1500)), None).with_slow_syncs();
        let disks = Disks::new(&power);
        let all = Mutex::new(Confirmed::default());

        if let Ok(engine) = disks.open(&small_options()) {
            thread::scope(|scope| {
                for number in 0..THREADS as u64 {
                    let (engine, all) = (&engine, &all);

                    scope.spawn(move || {
                        // Each thread only deletes its own blobs
                        let mut confirmed = Confirmed::default();
                        let mut random = Random(seed * 100 + number);

                        while step(engine, &mut confirmed, &mut random).is_ok() {}

                        let mut all = all.lock().unwrap();
                        all.blobs.extend(confirmed.blobs);
                        all.deleted.extend(confirmed.deleted);
                        all.uncertain.extend(confirmed.uncertain);
                    });
                }
            });
        }

        let disks = disks.restart(&mut random, &Power::new(None, None));
        let engine = disks.open(&small_options()).unwrap();
        let mut confirmed = all.into_inner().unwrap();
        check(&engine, &mut confirmed, THREADS, &format!("seed {seed}"));
        engine.close().unwrap();
        check_rebuilt_index(&disks, &small_options(), &mut confirmed, &format!("seed {seed}"));
    }
}
