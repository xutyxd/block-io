//! The first steps with the engine: `cargo run --example quick_start`

use std::error::Error;
use std::fs::{self, File};
use std::io;
use std::path::Path;

use block_io::{Engine, EngineOptions, UploadOptions};

fn main() -> Result<(), Box<dyn Error>> {
    let folder = Path::new("target/quick-start");
    fs::create_dir_all(folder)?;
    // Open the folder of the engine, or create it. Smaller containers than usual, because this is only a test
    let options = EngineOptions {
        container_size: 64 * 1024 * 1024,
        ..EngineOptions::default()
    };
    let engine = Engine::open(&folder.join("storage"), options)?;

    // Save a file. The metadata is yours: the engine keeps it, but it does not read it
    let first = engine.store(&mut File::open("Cargo.lock")?, b"Cargo.lock".to_vec())?;
    println!("Saved {} bytes as {}", first.size, first.id);

    // Save it piece by piece, choosing how. Nothing exists until `commit` ends
    let mut writer = engine.create(UploadOptions {
        max_chain: 0,
        ..UploadOptions::default()
    })?;
    writer.write(b"Hello, ")?;
    writer.write(b"Block IO")?;
    let second = writer.commit(Vec::new())?;

    // Read only a part
    let mut reader = engine.read(second.id, Some(7..15))?;
    println!("A part of the second one: {}", io::read_to_string(&mut reader)?);

    // Read it complete, to a file
    let mut copy = File::create(folder.join("copy.lock"))?;
    io::copy(&mut engine.read(first.id, None)?, &mut copy)?;

    // Delete it, and check that the rest is fine
    engine.delete(first.id)?;
    println!("Everything is fine: {}", engine.verify()?.is_fine());

    engine.close()?;

    Ok(())
}
