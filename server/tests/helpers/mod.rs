//! What the tests of the service share. Each file only uses a part of it
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use block_io_server::{App, EnvironmentService};
use serde_json::Value;
use tempfile::TempDir;

/// A service that runs inside the test
pub struct Service {
    pub app: App,
    pub folder: TempDir,
}

impl Service {
    pub fn start(variables: &[(&str, &str)]) -> Service {
        let folder = TempDir::new().unwrap();
        let app = start_in(folder.path(), variables);

        Service { app, folder }
    }

    pub fn port(&self) -> u16 {
        self.app.port
    }

    pub fn metric(&self, name: &str) -> f64 {
        metric(self.app.metrics_port, name)
    }
}

pub fn start_in(folder: &Path, variables: &[(&str, &str)]) -> App {
    let mut values = HashMap::from([
        ("SERVER_PORT", "0"),
        ("METRICS_PORT", "0"),
        ("LOG_LEVEL", "error"),
        // Each one takes the space of a container from the start, and there are many at the same time
        ("CONTAINER_SIZE", "64MiB"),
        ("DATA_FOLDER", folder.to_str().unwrap()),
        ("MAINTENANCE_INTERVAL", "0"),
        ("VERIFICATION_INTERVAL", "0"),
    ]);
    values.extend(variables.iter().copied());
    let environment = EnvironmentService::from(|name| values.get(name).map(|value| value.to_string()));

    let mut app = App::new(environment.unwrap()).unwrap();
    app.start().unwrap();

    app
}

/// The real program, in another process, to be able to kill it
pub struct Program {
    pub process: Child,
    pub port: u16,
    pub metrics_port: u16,
}

impl Program {
    pub fn start(folder: &Path, variables: &[(&str, &str)]) -> Program {
        // Writing more than what the system allows has to be an error, not a signal that kills it
        let mut process = Command::new("sh")
            .args(["-c", "trap '' XFSZ; exec \"$0\"", env!("CARGO_BIN_EXE_block-io-server")])
            .envs([("SERVER_PORT", "0"), ("METRICS_PORT", "0")])
            .env("DATA_FOLDER", folder)
            .env("CONTAINER_SIZE", "64MiB")
            .envs(variables.iter().copied())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(process.stdout.take().unwrap()).lines();

        // The port is in the logs
        let started: Value = loop {
            let line: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();

            if line["msg"] == "Server listening" {
                break line;
            }
        };
        // Somebody has to continue reading them
        thread::spawn(move || lines.for_each(drop));

        Program {
            process,
            port: started["port"].as_u64().unwrap() as u16,
            metrics_port: started["metrics_port"].as_u64().unwrap() as u16,
        }
    }

    pub fn send_signal(&self, name: &str) {
        let id = self.process.id().to_string();
        // The kill of the shell: not every system has it as a program
        let status = Command::new("sh")
            .args(["-c", "kill -s \"$0\" \"$1\"", name, &id])
            .status();
        assert!(status.unwrap().success());
    }

    /// Waits for it to end. Says if it ended well
    pub fn wait(&mut self) -> bool {
        self.process.wait().unwrap().success()
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
    /// The connection was closed before the end of the body
    pub is_cut: bool,
}

impl Answer {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|_| panic!("it is not JSON: {self:?}"))
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers.get(name).map(String::as_str).unwrap_or_default()
    }
}

/// Opens a connection and sends the start of a request
pub fn open(port: u16, start: &str, headers: &[(&str, &str)]) -> TcpStream {
    let mut connection = TcpStream::connect(("127.0.0.1", port)).unwrap();
    connection.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let mut text = format!("{start} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");

    for (name, value) in headers {
        text += &format!("{name}: {value}\r\n");
    }

    connection.write_all((text + "\r\n").as_bytes()).unwrap();

    connection
}

/// Reads an answer. The body is given to `receive` while it arrives, and is not in the answer
pub fn read_answer(connection: TcpStream, mut receive: impl FnMut(&[u8])) -> Answer {
    let mut reader = BufReader::with_capacity(1024 * 1024, connection);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let status = line
        .split(' ')
        .nth(1)
        .unwrap_or_else(|| panic!("without answer: {line:?}"));
    let status = status.parse().unwrap();
    let mut headers = HashMap::new();

    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();

        let Some((name, value)) = line.trim_end().split_once(':') else {
            break;
        };
        headers.insert(name.to_lowercase(), value.trim().to_string());
    }

    let size = headers.get("content-length").map(|size| size.parse::<u64>().unwrap());
    let mut received = 0;

    while size.is_none_or(|size| received < size) {
        match reader.fill_buf() {
            Ok([]) | Err(_) => break,
            Ok(piece) => {
                receive(piece);
                let size = piece.len();
                received += size as u64;
                reader.consume(size);
            }
        }
    }

    Answer {
        status,
        headers,
        body: Vec::new(),
        is_cut: size.is_some_and(|size| received < size),
    }
}

pub fn send(port: u16, start: &str, headers: &[(&str, &str)], body: &[u8]) -> Answer {
    let size = body.len().to_string();
    let mut connection = open(port, start, &[headers, &[("Content-Length", &size)]].concat());
    // The service can answer without reading all of it
    let _ = connection.write_all(body);
    let mut content = Vec::new();
    let is_head = start.starts_with("HEAD");
    let mut answer = read_answer(connection, |piece| content.extend_from_slice(piece));
    answer.body = content;
    answer.is_cut &= !is_head;

    answer
}

pub fn get(port: u16, path: &str) -> Answer {
    send(port, &format!("GET {path}"), &[], &[])
}

pub fn upload(port: u16, content: &[u8]) -> String {
    let answer = send(port, "POST /blobs", &[], content);
    assert_eq!(answer.status, 201, "{answer:?}");

    answer.json()["id"].as_str().unwrap().to_string()
}

/// Value of a line of the metrics, with its labels
pub fn metric(port: u16, name: &str) -> f64 {
    let text = String::from_utf8(get(port, "/metrics").body).unwrap();
    let line = text.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(' '));

    line.unwrap_or_else(|| panic!("{name} is not in\n{text}"))
        .parse()
        .unwrap()
}

/// Waits until something happens, but not forever
pub fn wait_until(name: &str, is_done: impl Fn() -> bool) {
    let start = Instant::now();

    while !is_done() {
        assert!(start.elapsed() < Duration::from_secs(20), "it never happened: {name}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Content that can not be compressed, always the same for the same seed
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);

        value ^ (value >> 31)
    }

    pub fn bytes(&mut self, size: usize) -> Vec<u8> {
        let mut bytes: Vec<u8> = (0..size.div_ceil(8)).flat_map(|_| self.next().to_le_bytes()).collect();
        bytes.truncate(size);

        bytes
    }
}

impl Read for Random {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        let bytes = self.bytes(output.len());
        output.copy_from_slice(&bytes);

        Ok(output.len())
    }
}
