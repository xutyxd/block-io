//! Upload, download, list and delete, as who uses the API sees it.

mod helpers;

use helpers::{Random, Service, get, open, read_answer, send, upload};
use serde_json::json;

#[test]
fn should_upload_and_download() {
    let service = Service::start(&[]);
    let content = Random(1).bytes(3_000_000);
    let headers = [
        ("X-Blob-Metadata", "{\"name\":\"photo.jpg\"}"),
        ("X-Request-Id", "test-1"),
    ];
    let created = send(service.port(), "POST /blobs", &headers, &content);
    let blob = created.json();

    assert_eq!((created.status, created.header("x-request-id")), (201, "test-1"));
    assert_eq!(
        (&blob["size"], &blob["metadata"]),
        (&json!(3_000_000), &json!("{\"name\":\"photo.jpg\"}"))
    );
    assert!(blob["createdAt"].as_str().unwrap().ends_with('Z'));

    let path = format!("/blobs/{}", blob["id"].as_str().unwrap());
    let answer = get(service.port(), &path);

    assert!(answer.status == 200 && answer.body == content);
    assert_eq!(answer.header("x-blob-metadata"), "{\"name\":\"photo.jpg\"}");
    assert_eq!(answer.header("x-blob-created-at"), blob["createdAt"]);
    assert_eq!(answer.header("accept-ranges"), "bytes");

    let head = send(service.port(), &format!("HEAD {path}"), &[], &[]);

    assert_eq!(
        (head.status, head.header("content-length"), head.body.len()),
        (200, "3000000", 0)
    );
    assert_eq!(head.header("x-blob-metadata"), "{\"name\":\"photo.jpg\"}");
}

#[test]
fn should_accept_an_empty_blob() {
    let service = Service::start(&[]);
    let id = upload(service.port(), b"");
    let answer = get(service.port(), &format!("/blobs/{id}"));

    assert_eq!(
        (answer.status, answer.header("content-length"), answer.is_cut),
        (200, "0", false)
    );
}

#[test]
fn should_accept_a_body_without_known_size() {
    use std::io::Write;

    let service = Service::start(&[]);
    let mut connection = open(service.port(), "POST /blobs", &[("Transfer-Encoding", "chunked")]);
    connection.write_all(b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n").unwrap();
    assert_eq!(read_answer(connection, |_| {}).status, 201);

    let list = get(service.port(), "/blobs").json();
    let answer = get(service.port(), &format!("/blobs/{}", list["data"][0].as_str().unwrap()));
    assert_eq!(answer.body, b"hello world");
}

#[test]
fn should_download_a_part() {
    let service = Service::start(&[]);
    let content = Random(1).bytes(1_000_000);
    let id = upload(service.port(), &content);
    let start = format!("GET /blobs/{id}");

    for (range, expected) in [
        ("bytes=0-0", 0..1),
        ("bytes=400000-799999", 400_000..800_000),
        ("bytes=999990-", 999_990..1_000_000),
        ("bytes=-10", 999_990..1_000_000),
    ] {
        let answer = send(service.port(), &start, &[("Range", range)], &[]);
        let position = format!("bytes {}-{}/1000000", expected.start, expected.end - 1);

        assert_eq!(
            (answer.status, answer.header("content-range")),
            (206, position.as_str()),
            "{range}"
        );
        assert!(answer.body == content[expected], "{range}");
    }

    let answer = send(service.port(), &start, &[("Range", "bytes=1000000-")], &[]);
    assert_eq!(
        (answer.status, answer.header("content-range")),
        (416, "bytes */1000000")
    );
    assert_eq!(answer.json()["code"], "INVALID_RANGE");

    let answer = send(service.port(), &start, &[("Range", "bytes=0-1,5-6")], &[]);
    assert!(answer.status == 200 && answer.body == content);
}

#[test]
fn should_delete() {
    let service = Service::start(&[]);
    let id = upload(service.port(), b"hello");
    let delete = format!("DELETE /blobs/{id}");

    assert_eq!(send(service.port(), &delete, &[], &[]).status, 204);

    let answer = send(service.port(), &delete, &[], &[]);
    assert_eq!(
        (answer.status, answer.json()["code"].as_str()),
        (404, Some("NOT_FOUND"))
    );
    assert_eq!(get(service.port(), &format!("/blobs/{id}")).status, 404);
}

#[test]
fn should_list_in_pages() {
    let service = Service::start(&[]);
    let mut ids: Vec<_> = (0..5).map(|number| upload(service.port(), &[number])).collect();
    ids.sort();
    let mut found = Vec::new();
    let mut path = "/blobs?limit=2".to_string();

    loop {
        let page = get(service.port(), &path).json();
        let data = page["data"].as_array().unwrap();
        found.extend(data.iter().map(|id| id.as_str().unwrap().to_string()));

        let Some(next) = page["nextPageToken"].as_str() else {
            break;
        };
        path = format!("/blobs?limit=2&after={next}");
    }

    assert_eq!(found, ids);
}

#[test]
fn should_join_blobs() {
    let service = Service::start(&[]);
    let (first, second) = (upload(service.port(), b"hello "), upload(service.port(), b"world"));
    let body = json!({ "parts": [first, second, first] }).to_string();
    let answer = send(
        service.port(),
        "POST /blobs/join",
        &[("X-Blob-Metadata", "all")],
        body.as_bytes(),
    );

    assert_eq!((answer.status, &answer.json()["metadata"]), (201, &json!("all")));

    let answer = get(
        service.port(),
        &format!("/blobs/{}", answer.json()["id"].as_str().unwrap()),
    );
    assert_eq!(answer.body, b"hello worldhello ");

    let missing = json!({ "parts": ["0".repeat(32)] }).to_string();
    for (body, status) in [
        (missing.as_str(), 404),
        ("{\"parts\":[\"x\"]}", 400),
        ("{\"parts\":[],\"other\":1}", 400),
        ("not json", 400),
    ] {
        assert_eq!(
            send(service.port(), "POST /blobs/join", &[], body.as_bytes()).status,
            status,
            "{body}"
        );
    }
}

#[test]
fn should_choose_how_to_save() {
    let service = Service::start(&[]);
    let content = Random(1).bytes(1_000_000);
    let stats = || get(service.port(), "/stats").json();

    // Cut always at the same size, so the pieces are the largest that there can be: 512 KiB
    let answer = send(service.port(), "POST /blobs?deduplication=file", &[], &content);
    assert_eq!((answer.status, &stats()["chunks"]), (201, &json!(2)));
    // Cut by its content: other pieces, and more of them
    let answer = send(
        service.port(),
        "POST /blobs?deduplication=chunks&max_chain=0",
        &[],
        &content,
    );
    assert!(answer.status == 201 && stats()["chunks"].as_u64().unwrap() > 5);
}

#[test]
fn should_reject_what_it_does_not_understand() {
    let service = Service::start(&[]);
    let id = upload(service.port(), b"hello");
    let large = "a".repeat(17_000);

    for (start, headers, status, code) in [
        ("GET /blobs/abc", vec![], 400, "BAD_REQUEST"),
        ("GET /blobs/%FF%FF", vec![], 400, "BAD_REQUEST"),
        ("GET /blobs?limit=0", vec![], 400, "BAD_REQUEST"),
        ("GET /blobs?limit=99999", vec![], 400, "BAD_REQUEST"),
        ("GET /blobs?after=x", vec![], 400, "BAD_REQUEST"),
        ("GET /blobs?limt=5", vec![], 400, "BAD_REQUEST"),
        ("POST /blobs?deduplication=none", vec![], 400, "BAD_REQUEST"),
        ("POST /blobs?max_chain=33", vec![], 400, "BAD_REQUEST"),
        ("POST /blobs?max_chain=-1", vec![], 400, "BAD_REQUEST"),
        ("POST /blobs", vec![("X-Blob-Metadata", "ñ")], 400, "BAD_REQUEST"),
        (
            "POST /blobs",
            vec![("X-Blob-Metadata", large.as_str())],
            400,
            "BAD_REQUEST",
        ),
        ("GET /other", vec![], 404, "NOT_FOUND"),
        ("GET /metrics", vec![], 404, "NOT_FOUND"),
        ("PUT /blobs", vec![], 405, "METHOD_NOT_ALLOWED"),
    ] {
        let answer = send(service.port(), start, &headers, &[]);

        assert_eq!(
            (answer.status, answer.json()["code"].as_str()),
            (status, Some(code)),
            "{start}"
        );
        assert!(!answer.json()["reason"].as_str().unwrap().is_empty() && !answer.header("x-request-id").is_empty());
    }

    // Nothing of that changed anything
    assert_eq!(get(service.port(), "/blobs").json()["data"], json!([id]));
}

#[test]
fn should_ask_for_the_token() {
    let service = Service::start(&[("ACCESS_TOKEN", "secret")]);
    let with = |token: &str| send(service.port(), "GET /blobs", &[("Authorization", token)], &[]).status;

    assert_eq!(get(service.port(), "/blobs").json()["code"], "UNAUTHORIZED");
    assert_eq!(
        (with("Bearer wrong"), with("secret"), with("Bearer secret")),
        (401, 401, 200)
    );
    // Who checks if it works does not need it
    assert_eq!(get(service.port(), "/health-check").status, 200);
}
