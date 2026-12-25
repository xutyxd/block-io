//! Stores real files, reads them again and says how it went. The files are only read
//!
//! cargo run --release --example measure -- <store folder> <maximum GiB> <threads> <longest chain> <files or folders...>

use std::error::Error;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use block_io::{BlobId, Engine, EngineOptions, UploadOptions};

const MIB: f64 = 1024.0 * 1024.0;

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [folder, maximum, threads, max_chain, sources @ ..] = arguments.as_slice() else {
        return Err("measure <store folder> <maximum GiB> <threads> <longest chain> <files or folders...>".into());
    };

    let limit = (maximum.parse::<f64>()? * 1024.0 * MIB) as u64;
    let threads: usize = threads.parse()?;
    let options = UploadOptions {
        max_chain: max_chain.parse()?,
        ..UploadOptions::default()
    };
    let mut files = Vec::new();
    let mut size = 0;

    for source in sources {
        find_files(Path::new(source), limit, &mut size, &mut files)?;
    }

    // Read them before, to measure the engine and not the source
    let start = Instant::now();
    each(threads, &files, |path| {
        let _ = std::io::copy(&mut File::open(path).unwrap(), &mut std::io::sink());
    });
    print_speed("Read the source", size, start);

    let engine = Engine::open(Path::new(folder), EngineOptions::default())?;
    let blobs: Mutex<Vec<(PathBuf, BlobId)>> = Mutex::default();
    let start = Instant::now();
    each(threads, &files, |path| {
        let metadata = path.to_string_lossy().into_owned().into_bytes();
        let mut writer = engine.create(options).unwrap();
        let mut file = File::open(path).unwrap();
        let mut buffer = vec![0; 256 * 1024];

        loop {
            let size = file.read(&mut buffer).unwrap();

            if size == 0 {
                break;
            }

            writer.write(&buffer[..size]).unwrap();
        }

        let info = writer.commit(metadata).unwrap();
        blobs.lock().unwrap().push((path.clone(), info.id));
    });
    print_speed("Upload", size, start);

    let stats = engine.stats()?;
    let percent = stats.alive_size as f64 * 100.0 / size as f64;
    println!(
        "{} files, {:.0} MiB -> {:.0} MiB ({percent:.2} %)",
        files.len(),
        size as f64 / MIB,
        stats.alive_size as f64 / MIB
    );
    println!(
        "{} chunks, index of {:.1} MiB",
        stats.chunks,
        folder_size(&Path::new(folder).join("index"))? as f64 / MIB
    );

    // Without closing it well, like after a crash
    drop(engine);
    let start = Instant::now();
    let engine = Engine::open(Path::new(folder), EngineOptions::default())?;
    println!(
        "Open after a crash: {:.2} s, {} records",
        start.elapsed().as_secs_f64(),
        engine.recovery().recovered_records
    );

    let blobs = blobs.into_inner().unwrap();
    let start = Instant::now();
    each(threads, &blobs, |(path, id)| {
        let mut stored = blake3::Hasher::new();
        let mut original = blake3::Hasher::new();
        std::io::copy(&mut engine.read(*id, None).unwrap(), &mut stored).unwrap();
        std::io::copy(&mut File::open(path).unwrap(), &mut original).unwrap();
        assert_eq!(stored.finalize(), original.finalize(), "{} changed", path.display());
    });
    print_speed("Download, compared with the source", size, start);

    let start = Instant::now();
    let report = engine.verify()?;
    print_speed(
        &format!("Verify {} chunks, fine: {}", report.checked_chunks, report.is_fine()),
        stats.alive_size,
        start,
    );
    println!(
        "{} chunks are differences, the longest chain is {}",
        report.differences, report.longest_chain
    );

    // Delete one of each two
    for (_, id) in blobs.iter().step_by(2) {
        engine.delete(*id)?;
    }

    let start = Instant::now();
    println!("{:?} in {:.2} s", engine.maintain()?, start.elapsed().as_secs_f64());
    assert!(engine.verify()?.is_fine());
    engine.close()?;

    let start = Instant::now();
    let engine = Engine::open(Path::new(folder), EngineOptions::default())?;
    println!("Open after closing: {:.2} s", start.elapsed().as_secs_f64());
    let expected = engine.stats()?;
    engine.close()?;

    fs::remove_file(Path::new(folder).join("index/index.redb"))?;
    let start = Instant::now();
    let engine = Engine::open(Path::new(folder), EngineOptions::default())?;
    println!("Create the index again: {:.2} s", start.elapsed().as_secs_f64());
    assert_eq!(
        (engine.stats()?.blobs, engine.stats()?.alive_size),
        (expected.blobs, expected.alive_size)
    );

    Ok(engine.close()?)
}

/// Does the same with all of them, in some threads
fn each<T: Sync>(threads: usize, items: &[T], action: impl Fn(&T) + Sync) {
    let next = AtomicUsize::new(0);

    thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    action(item);
                }
            });
        }
    });
}

fn print_speed(name: &str, size: u64, start: Instant) {
    let seconds = start.elapsed().as_secs_f64();
    println!("{name}: {seconds:.2} s, {:.0} MiB/s", size as f64 / MIB / seconds);
}

fn find_files(path: &Path, limit: u64, size: &mut u64, files: &mut Vec<PathBuf>) -> Result<(), Box<dyn Error>> {
    if path.is_dir() {
        let mut entries: Vec<PathBuf> = fs::read_dir(path)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<_, _>>()?;
        entries.sort();

        for entry in entries {
            find_files(&entry, limit, size, files)?;
        }

        return Ok(());
    }

    let length = fs::metadata(path)?.len();

    if *size + length <= limit {
        *size += length;
        files.push(path.to_path_buf());
    }

    Ok(())
}

fn folder_size(folder: &Path) -> Result<u64, Box<dyn Error>> {
    let mut size = 0;

    for entry in fs::read_dir(folder)? {
        size += entry?.metadata()?.len();
    }

    Ok(size)
}
