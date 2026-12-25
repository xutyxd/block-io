//! Stops and crashes of the real program.

mod helpers;

use std::io::Write;
use std::process::Command;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use helpers::{Program, Random, get, metric, open, read_answer, send, upload, wait_until};
use tempfile::TempDir;

const IN_PROGRESS: &str = "blockio_http_requests_in_progress";

#[test]
fn should_finish_the_uploads_before_stopping() {
    let folder = TempDir::new().unwrap();
    let mut program = Program::start(folder.path(), &[]);
    let mut connection = open(program.port, "POST /blobs", &[("Content-Length", "10")]);
    connection.write_all(b"hello").unwrap();
    wait_until("upload", || metric(program.metrics_port, IN_PROGRESS) == 2.0);

    program.send_signal("TERM");
    // Nobody else can enter
    wait_until("closed", || {
        std::net::TcpStream::connect(("127.0.0.1", program.port)).is_err()
    });
    connection.write_all(b"world").unwrap();
    let answer = read_answer(connection, |_| {});

    assert_eq!(answer.status, 201);
    assert!(program.wait());

    let program = Program::start(folder.path(), &[]);
    assert_eq!(metric(program.metrics_port, "blockio_blobs"), 1.0);
}

#[test]
fn should_stop_well_just_after_starting() {
    // Many at the same time, so the system has to stop some of them in the worst moment
    thread::scope(|scope| {
        for _ in 0..12 {
            scope.spawn(|| {
                let folder = TempDir::new().unwrap();

                for _ in 0..15 {
                    let mut program = Program::start(folder.path(), &[]);
                    program.send_signal("TERM");
                    assert!(program.wait());
                }
            });
        }
    });
}

#[test]
fn should_not_wait_forever_to_stop() {
    let folder = TempDir::new().unwrap();
    let mut program = Program::start(folder.path(), &[("SHUTDOWN_TIMEOUT", "1s")]);
    let mut first = open(program.port, "POST /blobs", &[("Content-Length", "10")]);
    let mut second = open(program.port, "POST /blobs", &[("Transfer-Encoding", "chunked")]);
    first.write_all(b"hello").unwrap();
    second.write_all(b"5\r\nhello\r\n").unwrap();
    wait_until("uploads", || metric(program.metrics_port, IN_PROGRESS) == 3.0);
    let start = Instant::now();
    program.send_signal("TERM");

    assert!(program.wait());
    assert!((1..4).contains(&start.elapsed().as_secs()), "{:?}", start.elapsed());

    // Half a file is never saved
    let program = Program::start(folder.path(), &[]);
    assert_eq!(metric(program.metrics_port, "blockio_blobs"), 0.0);
}

#[test]
fn should_keep_what_it_confirmed_when_it_is_killed() {
    let folder = TempDir::new().unwrap();
    let confirmed = Mutex::new(Vec::new());

    for round in 0..4 {
        let mut program = Program::start(folder.path(), &[("CONTAINER_SIZE", "16MiB")]);
        let port = program.port;

        thread::scope(|scope| {
            for number in 0..4 {
                let confirmed = &confirmed;

                scope.spawn(move || {
                    for step in 0.. {
                        let seed = round * 1_000_000 + number * 1000 + step;
                        let content = Random(seed).bytes(300_000);
                        // When it dies, the connection fails
                        let result = std::panic::catch_unwind(|| upload(port, &content));

                        match result {
                            Ok(id) => confirmed.lock().unwrap().push((id, seed)),
                            Err(_) => return,
                        }
                    }
                });
            }

            thread::sleep(Duration::from_millis(400 + round * 150));
            program.process.kill().unwrap();
            program.process.wait().unwrap();
        });
    }

    let program = Program::start(folder.path(), &[]);
    let confirmed = confirmed.into_inner().unwrap();
    assert!(confirmed.len() > 20, "only {}", confirmed.len());

    for (id, seed) in &confirmed {
        let answer = get(program.port, &format!("/blobs/{id}"));
        assert!(
            answer.status == 200 && answer.body == Random(*seed).bytes(300_000),
            "{id}"
        );
    }

    send(program.port, "POST /maintenance/verification", &[], &[]);
    wait_until("verification", || {
        get(program.port, "/maintenance/verification").json()["report"]["isFine"] == true
    });
}

#[test]
fn should_ask_for_a_restart_after_a_failed_write() {
    let folder = TempDir::new().unwrap();
    let program = Program::start(folder.path(), &[]);
    let id = upload(program.port, b"hello");
    // From now on the system does not let it write after the first 5 MB of a file
    let limit = ["--pid", &program.process.id().to_string(), "--fsize=5000000"];
    assert!(Command::new("prlimit").args(limit).status().unwrap().success());

    let answer = send(program.port, "POST /blobs", &[], &Random(1).bytes(10_000_000));
    assert_eq!(
        (answer.status, answer.json()["code"].as_str()),
        (500, Some("INTERNAL_SERVER_ERROR"))
    );

    let answer = send(program.port, "POST /blobs", &[], b"other");
    assert_eq!(
        (answer.status, answer.json()["code"].as_str()),
        (503, Some("READ_ONLY"))
    );
    // It can still be read, but Docker and Kubernetes see that something is wrong
    assert_eq!(get(program.port, &format!("/blobs/{id}")).body, b"hello");
    assert_eq!(get(program.port, "/health-check").status, 503);
    assert_eq!(metric(program.metrics_port, "blockio_read_only"), 1.0);
    drop(program);

    let program = Program::start(folder.path(), &[]);
    assert_eq!(get(program.port, "/health-check").status, 200);
    assert_eq!(get(program.port, &format!("/blobs/{id}")).body, b"hello");
    upload(program.port, b"other");
}

#[test]
fn should_explain_why_it_does_not_start() {
    let run = |name: &str, value: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_block-io-server"))
            .env(name, value)
            .output()
            .unwrap();
        let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();

        (output.status.success(), text)
    };

    let (is_fine, text) = run("MAX_SIZE", "lots");
    assert!(
        !is_fine && text.contains("MAX_SIZE is not a size like 500GiB: lots"),
        "{text}"
    );

    let (is_fine, text) = run("DATA_FOLDER", "/proc/nothing");
    assert!(!is_fine && text.contains("Server can not start"), "{text}");
}
