//! Stats, metrics and the tasks that the service does by itself.

mod helpers;

use helpers::{Random, Service, get, send, start_in, upload, wait_until};
use serde_json::json;
use tempfile::TempDir;

#[test]
fn should_say_how_many_files_there_are_and_what_they_take() {
    let service = Service::start(&[("MAX_SIZE", "10GiB")]);
    let content = Random(1).bytes(1_000_000);

    for _ in 0..4 {
        upload(service.port(), &content);
    }

    let stats = get(service.port(), "/stats").json();
    let number = |name: &str| stats[name].as_u64().unwrap();

    assert_eq!((number("blobs"), number("blobsSize")), (4, 4_000_000));
    // Four times the same: it is only once on disk
    assert!((1_000_000..1_050_000).contains(&number("storedSize")), "{stats}");
    assert!((70.0..=75.0).contains(&stats["savedPercent"].as_f64().unwrap()));
    assert_eq!(number("maxSize"), 10 << 30);
    assert_eq!(
        number("diskSize"),
        number("storedSize") + number("garbageSize") + number("retiredSize") + number("reservedSize")
    );
    assert!(number("volumeFreeSize") > 0 && number("indexSize") > 0);

    let activity = &stats["sinceStart"];
    assert_eq!(activity["receivedSize"], 4_000_000);
    assert_eq!(
        activity["repeatedChunks"].as_u64().unwrap(),
        activity["completeChunks"].as_u64().unwrap() * 3
    );

    // The metrics say the same
    assert_eq!(service.metric("blockio_blobs"), 4.0);
    assert_eq!(service.metric("blockio_blobs_bytes"), 4_000_000.0);
    assert_eq!(service.metric("blockio_stored_bytes"), number("storedSize") as f64);
    assert_eq!(service.metric("blockio_max_bytes"), (10_u64 << 30) as f64);
}

#[test]
fn should_count_the_requests() {
    let service = Service::start(&[]);
    let id = upload(service.port(), b"hello");
    get(service.port(), &format!("/blobs/{id}"));
    get(service.port(), &format!("/blobs/{}", "0".repeat(32)));
    send(service.port(), "INVENTED /whatever", &[], &[]);

    for (labels, expected) in [
        ("method=\"POST\",route=\"/blobs\",status=\"201\"", 1.0),
        ("method=\"GET\",route=\"/blobs/{id}\",status=\"200\"", 1.0),
        ("method=\"GET\",route=\"/blobs/{id}\",status=\"404\"", 1.0),
        ("method=\"unknown\",route=\"unknown\",status=\"404\"", 1.0),
    ] {
        let name = format!("blockio_http_requests_total{{{labels}}}");
        wait_until(labels, || {
            String::from_utf8(get(service.app.metrics_port, "/metrics").body)
                .unwrap()
                .contains(&format!("{name} {expected}\n"))
        });
    }

    let count = "blockio_http_request_duration_seconds_count{method=\"GET\",route=\"/blobs/{id}\"}";
    assert_eq!(service.metric(count), 2.0);
    assert_eq!(service.metric("blockio_http_received_bytes_total"), 5.0);
    assert!(service.metric("process_resident_memory_bytes") > 1_000_000.0);
}

#[test]
fn should_write_metrics_that_can_be_read() {
    let service = Service::start(&[("APP_VERSION", "1.2.3")]);
    upload(service.port(), b"hello");
    let answer = get(service.app.metrics_port, "/metrics");
    let text = String::from_utf8(answer.body.clone()).unwrap();
    let mut families = Vec::new();

    assert_eq!(
        answer.header("content-type"),
        "text/plain; version=0.0.4; charset=utf-8"
    );
    assert!(text.contains("blockio_build_info{version=\"1.2.3\",revision=\"\"} 1\n"));

    for line in text.lines() {
        if let Some(family) = line.strip_prefix("# TYPE ") {
            let name = family.split(' ').next().unwrap().to_string();
            // Prometheus rejects everything if one is repeated
            assert!(!families.contains(&name), "{name} is repeated");
            families.push(name);
            continue;
        }

        if line.starts_with("# HELP ") {
            continue;
        }

        let (name, value) = line.rsplit_once(' ').unwrap();
        assert!(value.parse::<f64>().is_ok(), "{line}");
        assert!(name.starts_with(families.last().unwrap().as_str()), "{line}");
    }

    assert!(families.len() > 30);
}

#[test]
fn should_recover_the_space_when_it_is_asked() {
    let service = Service::start(&[("RETIRED_TIME", "0"), ("CONTAINER_SIZE", "2MiB")]);
    let mut random = Random(1);
    let ids: Vec<_> = (0..10)
        .map(|_| upload(service.port(), &random.bytes(1_000_000)))
        .collect();

    for id in &ids[1..] {
        assert_eq!(
            send(service.port(), &format!("DELETE /blobs/{id}"), &[], &[]).status,
            204
        );
    }

    assert!(service.metric("blockio_disk_bytes{state=\"garbage\"}") > 8_000_000.0);
    assert_eq!(send(service.port(), "POST /maintenance", &[], &[]).status, 202);
    wait_until("maintenance", || {
        get(service.port(), "/maintenance").json()["runs"] == 1
    });

    let task = get(service.port(), "/maintenance").json();
    assert!(task["report"]["freedSize"].as_u64().unwrap() > 7_000_000, "{task}");
    assert_eq!(
        service.metric("blockio_freed_bytes_total"),
        task["report"]["freedSize"].as_f64().unwrap()
    );
    assert!(service.metric("blockio_disk_bytes{state=\"garbage\"}") < 2_000_000.0);
    assert_eq!(get(service.port(), &format!("/blobs/{}", ids[0])).status, 200);
}

#[test]
fn should_remember_the_last_verification() {
    let folder = TempDir::new().unwrap();
    let options = [("VERIFICATION_INTERVAL", "7d")];
    let app = start_in(folder.path(), &options);
    // The first time it does it at once
    wait_until("first", || {
        get(app.port, "/maintenance/verification").json()["runs"] == 1
    });
    let first = get(app.port, "/maintenance/verification").json();
    app.stop();

    let app = start_in(folder.path(), &options);
    let second = get(app.port, "/maintenance/verification").json();

    assert_eq!((&second["runs"], &second["isRunning"]), (&json!(0), &json!(false)));
    assert_eq!(second["finishedAt"], first["finishedAt"]);
    assert_eq!(second["report"]["isFine"], true);
    app.stop();
}
