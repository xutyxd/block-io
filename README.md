<p align="center">
  <img alt="Block IO" src="assets/hero.svg" width="100%">
</p>

<p align="center">
  <img alt="Engine ready" src="https://img.shields.io/badge/engine-ready-35c28b?style=flat-square&labelColor=0e2745">
  <img alt="HTTP service ready" src="https://img.shields.io/badge/HTTP%20service-ready-35c28b?style=flat-square&labelColor=0e2745">
  <img alt="S3 API later" src="https://img.shields.io/badge/S3%20API-later-5b7088?style=flat-square&labelColor=0e2745">
  <img alt="Written in Rust" src="https://img.shields.io/badge/made%20with-Rust-ec7628?style=flat-square&labelColor=0e2745">
  <img alt="Docker image of 5 MB" src="https://img.shields.io/badge/image-5%20MB-3398c8?style=flat-square&labelColor=0e2745">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-3398c8?style=flat-square&labelColor=0e2745"></a>
</p>

<p align="center">
  <a href="#-quick-start"><b>Quick start</b></a> ·
  <a href="docs/guia.md"><b>Guide (Spanish)</b></a> ·
  <a href="docs/servicio.md"><b>Service (Spanish)</b></a> ·
  <a href="docs/diseno-v1.md"><b>Design (Spanish)</b></a>
</p>

**Block IO** is free storage for your own server, in the style of S3. It is made to not lose anything when the power
goes, and to not save twice what it already has.

This repository is the **engine**: it receives bytes, saves them and gives you an id. You can use it as a Rust library or
as an HTTP service. It is the successor of [diskio-core](https://github.com/xutyxd/diskio-core).

> [!NOTE]
> The engine and its HTTP service work and are tested. The S3 API does not exist yet, so S3 clients can not use it today.

## ✨ Features

- 🧩 **Shares what is repeated.** Files are cut into chunks, and each different chunk is saved once.
- 🪄 **Saves only what changes.** A chunk that looks like another one is saved as the difference with it.
- 🗜️ **Compresses** with zstd, but only what gets smaller.
- ⚡ **Made for power cuts.** What was confirmed is still there after them.
- 🔎 **Checks everything it reads.** A damaged file gives an error, never wrong data.
- 🧰 **Easy to back up.** One folder to copy, without stopping. The rest can be created again from it.
- 📈 **Tells you how it is going.** How many files there are, what they weigh, what they really take, and much more.
- 🪶 **Small.** The Docker image is 5 MB, and a file of 17 GiB went up and down using 29 MiB of memory.

## 🧱 How it saves a file

<img alt="A file is cut into chunks. The ones already stored are only noted, for the ones that look like another only the difference is written, and the new ones are compressed and written." src="assets/en/save.svg" width="100%">

## 💾 How much it saves

<img alt="Space on disk compared with the original: monthly copies of a project 7%, own projects 3%, music 94%, photos 96%." src="assets/en/space.svg" width="100%">

| Data | Original | On disk |
|---|---:|---:|
| 12 monthly copies of a project, each one in a `.tar` | 1,737 MiB | **120 MiB** |
| 3 projects, one copy per commit | 720 MiB | **20 MiB** |
| Music | 1,024 MiB | **968 MiB** |
| WhatsApp photos | 410 MiB | **395 MiB** |

It saves a lot with **copies, versions and code**. It saves almost nothing with music, photos and films, because they are
already compressed. The copies were made from the git history of real projects. Everything was read again and compared
with the original.

## ⚡ What about power cuts?

<img alt="First the chunks are written and the disk confirms, then the list of chunks is written and the disk confirms, and only then the engine answers that the file is saved." src="assets/en/power-cut.svg" width="100%">

The tests cut the power in thousands of different moments, on a **simulated** disk that loses what was not confirmed.
On real disks it was tested by killing the process, not by unplugging the computer.

It keeps **one copy** of your data: if the disk dies, you need a backup.

## 🚀 Quick start

### As a service

```bash
docker build -t block-io .
```

```bash
docker run -d --name block-io --stop-timeout 30 -p 127.0.0.1:8080:8080 -p 127.0.0.1:9090:9090 -v block-io:/data block-io
```

Save a file, and read it again with the id of the answer:

```bash
curl --data-binary @photo.jpg localhost:8080/blobs
```

```bash
curl -o copy.jpg localhost:8080/blobs/<id>
```

> [!WARNING]
> It has no users. Whoever reaches the port can read and delete everything, so do not open it to the internet.

All the settings are in [.env.example](.env.example).

### From Rust

You need Linux, a recent [Rust](https://rustup.rs) and a C compiler.

```bash
cargo run --example quick_start
```

It is not on crates.io yet. To use it in your project, add it by its folder:

```toml
[dependencies]
block-io = { path = "../block-io" }
```

```rust
use std::error::Error;
use std::fs::File;
use std::io;
use std::path::Path;

use block_io::{Engine, EngineOptions};

fn main() -> Result<(), Box<dyn Error>> {
    let engine = Engine::open(Path::new("storage"), EngineOptions::default())?;

    // Save a file. The metadata is yours: the engine keeps it, but it does not read it
    let info = engine.store(&mut File::open("photo.jpg")?, b"photo.jpg".to_vec())?;

    // Read it again
    let mut copy = File::create("copy.jpg")?;
    io::copy(&mut engine.read(info.id, None)?, &mut copy)?;

    engine.delete(info.id)?;
    engine.close()?;

    Ok(())
}
```

More in [examples/quick_start.rs](examples/quick_start.rs): uploads piece by piece, and reading only a part.

## 📈 How is it going?

```bash
curl localhost:8080/stats
```

```json
{
    "blobs": 3,
    "blobsSize": 365644,
    "storedSize": 114864,
    "savedPercent": 68.6,
    ...
}
```

`blobsSize` is what your files weigh, and `storedSize` is what they really take.

For your dashboards and alerts there are Prometheus metrics in `localhost:9090/metrics`: space, traffic, errors, how slow
the disk is, and damaged files. They have their own port, so it can be opened without giving access to the files. The
useful queries are in [the guide of the service](docs/servicio.md#-métricas).

## 🔧 Choose how each file is saved

A difference needs the chunk that it is compared with. `max_chain` is how many other chunks can be needed to read one,
and you choose it in each upload:

| `max_chain` | For |
|---|---|
| `0` | No differences. Every chunk can be read alone |
| `1` (default) | Almost everything. A difference always needs a complete chunk |
| `2` to `32` | What you can afford to lose. A bit smaller, slower to read, and a damaged chunk breaks more files |

In our tests, long chains only saved 2-3% more.

## 🧩 Where it fits

<img alt="Your apps talk S3 with the API, which uses PostgreSQL for the names and the engine for the content. The engine is the only one that touches the disk." src="assets/en/pieces.svg" width="100%">

## 🧪 Tests

```bash
cargo test --workspace
```

Or everything that is checked before a release, without installing Rust:

```bash
docker build --target test .
```

To measure it with your own files (it only reads them), with 10 GiB at most, 1 upload at a time and `max_chain` 1:

```bash
cargo run --release --example measure -- /tmp/block-io-test 10 1 1 ~/Music
```

On a laptop with a SATA SSD: 60 MiB/s uploading music one file at a time, 100 MiB/s with four, and 64 MB of memory.

## 📚 Documentation

| Read this | To know |
|---|---|
| [Guide](docs/guia.md) 🇪🇸 | How everything works, with drawings. **Start here** |
| [Service](docs/servicio.md) 🇪🇸 | How to run it, its routes, its metrics and what to watch |
| [Design](docs/diseno-v1.md) 🇪🇸 | Why it is like this, what was measured and what comes next |
| [Releases](docs/publicar.md) 🇪🇸 | How a version is made, and what the image has inside |
| [Style](docs/estilo.md) 🇪🇸 | How the code is written, to read it without knowing Rust |

## 📝 License

[MIT](LICENSE). The licenses of the libraries it uses are inside the image, in `/licenses`.

Developed in [git.xuty.dev](https://git.xuty.dev/xuty-lab/block-io). GitHub is a copy.

<p align="left">
  Made with ☕ by
  <a href="https://github.com/xutyxd">
    XutyXD
  </a>
</p>
