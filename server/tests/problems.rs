//! What happens when the network, the disk or who uses the service fail.

mod helpers;

use std::io::Write;
use std::net::Shutdown;
use std::os::unix::fs::FileExt;
use std::{fs, thread};

use helpers::{Random, Service, get, open, read_answer, send, upload, wait_until};
use serde_json::json;

const INTERRUPTED_UPLOADS: &str = "blockio_http_interrupted_transfers_total{kind=\"upload\"}";
const INTERRUPTED_DOWNLOADS: &str = "blockio_http_interrupted_transfers_total{kind=\"download\"}";
const IN_PROGRESS: &str = "blockio_http_requests_in_progress";

/// Changes some bytes in the middle of the data
fn damage(service: &Service, position: u64) {
    let path = service.folder.path().join("containers/0000000001.bio");
    let file = fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
    let mut bytes = [0; 8];
    file.read_exact_at(&mut bytes, position).unwrap();
    file.write_all_at(&bytes.map(|byte| !byte), position).unwrap();
}

#[test]
fn should_forget_an_upload_that_was_cut() {
    let service = Service::start(&[]);
    let half = Random(1).bytes(10_000_000);

    // It says 20 MB, sends 10 MB and goes away
    let mut connection = open(service.port(), "POST /blobs", &[("Content-Length", "20000000")]);
    connection.write_all(&half).unwrap();
    connection.shutdown(Shutdown::Write).unwrap();
    drop(connection);
    wait_until("first", || service.metric(INTERRUPTED_UPLOADS) == 1.0);

    // Without a size, the end must also be the correct one
    let mut connection = open(service.port(), "POST /blobs", &[("Transfer-Encoding", "chunked")]);
    connection.write_all(b"5\r\nhello\r\n").unwrap();
    drop(connection);
    wait_until("second", || service.metric(INTERRUPTED_UPLOADS) == 2.0);

    assert_eq!(get(service.port(), "/blobs").json()["data"], json!([]));

    // What it wrote is garbage until the maintenance
    assert!(service.metric("blockio_disk_bytes{state=\"garbage\"}") > 5_000_000.0);
}

#[test]
fn should_not_wait_forever() {
    let service = Service::start(&[("TRANSFER_TIMEOUT", "1s")]);
    let id = upload(service.port(), &Random(1).bytes(30_000_000));

    // One stops sending, and the other one stops reading
    let mut sender = open(service.port(), "POST /blobs", &[("Content-Length", "100")]);
    sender.write_all(b"hello").unwrap();
    let reader = open(service.port(), &format!("GET /blobs/{id}"), &[]);

    let answer = read_answer(sender, |_| {});
    assert_eq!(answer.status, 400);
    wait_until("download", || service.metric(INTERRUPTED_DOWNLOADS) == 1.0);
    assert!(read_answer(reader, |_| {}).is_cut);
    assert_eq!(get(service.port(), "/blobs").json()["data"], json!([id]));
}

#[test]
fn should_notice_that_who_downloads_went_away() {
    let service = Service::start(&[]);
    let id = upload(service.port(), &Random(1).bytes(30_000_000));
    let mut connection = open(service.port(), &format!("GET /blobs/{id}"), &[]);
    std::io::Read::read_exact(&mut connection, &mut [0; 1000]).unwrap();
    drop(connection);

    wait_until("download", || service.metric(INTERRUPTED_DOWNLOADS) == 1.0);
    // Only the request of the metrics
    wait_until("nothing else", || service.metric(IN_PROGRESS) == 1.0);
}

#[test]
fn should_limit_the_transfers() {
    let service = Service::start(&[("MAX_TRANSFERS", "2")]);
    let id = upload(service.port(), b"hello");
    let mut slow: Vec<_> = (0..2)
        .map(|_| open(service.port(), "POST /blobs", &[("Content-Length", "5")]))
        .collect();
    wait_until("both", || service.metric(IN_PROGRESS) == 3.0);

    let answer = get(service.port(), &format!("/blobs/{id}"));
    assert_eq!((answer.status, answer.header("retry-after")), (503, "1"));
    assert_eq!(answer.json()["code"], "TOO_MANY_TRANSFERS");
    // The rest does not have to wait
    assert_eq!(get(service.port(), "/health-check").status, 200);
    assert_eq!(get(service.port(), "/blobs").status, 200);

    for connection in &mut slow {
        connection.write_all(b"world").unwrap();
    }

    for connection in slow {
        assert_eq!(read_answer(connection, |_| {}).status, 201);
    }

    wait_until("a place", || {
        get(service.port(), &format!("/blobs/{id}")).body == b"hello"
    });
}

#[test]
fn should_count_a_download_until_its_last_byte() {
    let service = Service::start(&[("MAX_TRANSFERS", "1")]);
    let content = Random(1).bytes(30_000_000);
    let path = format!("/blobs/{}", upload(service.port(), &content));
    wait_until("the upload", || get(service.port(), &path).status == 200);
    wait_until("the download", || service.metric(IN_PROGRESS) == 1.0);

    // It already has an answer, but somebody still has to read most of it
    let mut slow = open(service.port(), &format!("GET {path}"), &[]);
    std::io::Read::read_exact(&mut slow, &mut [0; 12]).unwrap();
    assert_eq!(get(service.port(), &path).status, 503);

    drop(slow);
    wait_until("a place", || get(service.port(), &path).body == content);
}

#[test]
fn should_say_that_a_blob_is_damaged() {
    let service = Service::start(&[]);
    let content = Random(1).bytes(10_000_000);
    let id = upload(service.port(), &content);
    let path = format!("/blobs/{id}");

    // In the first piece there is still time to answer with an error
    damage(&service, 10_000);
    let answer = get(service.port(), &path);
    assert_eq!((answer.status, answer.json()["code"].as_str()), (500, Some("DAMAGED")));

    // Later, the only way is to close the connection: it never looks like it is complete
    damage(&service, 10_000);
    damage(&service, 9_000_000);
    let answer = get(service.port(), &path);
    assert!(answer.status == 200 && answer.is_cut);
    assert!(answer.body.len() > 5_000_000 && content.starts_with(&answer.body));
    assert_eq!(service.metric("blockio_damaged_reads_total"), 2.0);

    // The verification finds it, and uploading the same again repairs it
    let verify = || {
        let runs = get(service.port(), "/maintenance/verification").json()["runs"].clone();
        assert_eq!(
            send(service.port(), "POST /maintenance/verification", &[], &[]).status,
            202
        );
        wait_until("verification", || {
            get(service.port(), "/maintenance/verification").json()["runs"] != runs
        });

        get(service.port(), "/maintenance/verification").json()["report"].clone()
    };

    let report = verify();
    assert_eq!(
        (&report["isFine"], &report["damagedBlobs"]),
        (&json!(false), &json!([id]))
    );
    assert_eq!(service.metric("blockio_damaged_blobs"), 1.0);

    upload(service.port(), &content);
    assert_eq!(verify()["isFine"], true);
    assert_eq!(service.metric("blockio_damaged_blobs"), 0.0);
    assert!(get(service.port(), &path).body == content);
}

#[test]
fn should_reject_uploads_without_space() {
    let service = Service::start(&[("MAX_SIZE", "20MiB"), ("CONTAINER_SIZE", "4MiB")]);
    let mut random = Random(1);
    let mut ids = Vec::new();

    let answer = loop {
        let answer = send(service.port(), "POST /blobs", &[], &random.bytes(2_000_000));

        if answer.status != 201 {
            break answer;
        }
        ids.push(answer.json()["id"].as_str().unwrap().to_string());
    };

    assert_eq!((answer.status, answer.json()["code"].as_str()), (507, Some("NO_SPACE")));
    assert!(ids.len() > 5);
    // It is not broken: it can still be read, and deleting makes room
    assert_eq!(get(service.port(), "/health-check").status, 200);
    assert_eq!(get(service.port(), &format!("/blobs/{}", ids[0])).body.len(), 2_000_000);
}

#[test]
fn should_answer_many_at_the_same_time() {
    let service = Service::start(&[]);
    let port = service.port();

    thread::scope(|scope| {
        for number in 0..16 {
            scope.spawn(move || {
                for round in 0..5 {
                    let content = Random(number * 100 + round).bytes(500_000 + number as usize * 1000);
                    let id = upload(port, &content);
                    assert!(get(port, &format!("/blobs/{id}")).body == content);
                }
            });
        }
    });

    let stats = get(port, "/stats").json();
    assert_eq!((&stats["blobs"], &stats["isReadOnly"]), (&json!(80), &json!(false)));
    wait_until("nothing else", || service.metric(IN_PROGRESS) == 1.0);
}
