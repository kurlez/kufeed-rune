use super::*;
use crate::api::mock::{spawn, HttpResp, MockServer};
use crate::api::CookieJar;
use std::sync::{Arc, Barrier, Mutex};

const MEMBER_CATALOG: &str = r#"{"imgs":{},"items":{
    "article1":{"tabs":["sum","web"],"sum":{"html":"摘要一"}},
    "article2":{"tabs":["sum"],"sum":{"html":"摘要二"}}
}}"#;

const ADMIN_CATALOG: &str = r#"{"imgs":{},"items":{
    "article1":{"tabs":["sum","web"],"g":2,"sum":{"html":"摘要一"}}
}}"#;

fn member_server() -> (MockServer, Arc<Mutex<Vec<String>>>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let server = spawn(move |req| {
        if req.path.starts_with("/api/fulltext") || req.path.starts_with("/read/") {
            seen.lock().unwrap().push(req.path.clone());
        }
        let body = match req.path.as_str() {
            "/api/auth?op=me" => r#"{"user":{"username":"reader","role":"member"}}"#,
            "/api/feed?f=items" => r#"{"items":[{"id":"article1"},{"id":"article2"}]}"#,
            "/api/feed?f=search" | "/api/progress" => r#"{"items":{}}"#,
            "/api/state?p=todo,read" => r#"{"parts":{"read":{"items":{}},"todo":{"items":[]}}}"#,
            "/api/fulltext?f=pub" => MEMBER_CATALOG,
            "/api/fulltext?id=article1" => r#"{"web":{"html":"网页正文"}}"#,
            _ => return HttpResp::json(404, "{}"),
        };
        HttpResp::json(200, body)
    });
    (server, log)
}

#[test]
fn sync_precache_and_repeated_opens_share_the_catalog_and_advertised_tabs() {
    let (server, log) = member_server();
    let home = tests::tmp();
    let db = Db::open(&home).unwrap();
    let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
    let result = sync_all(&mut client, &db, 2, 0, true);
    assert!(result.online, "{}", result.message);
    assert_eq!(
        db.document("article1", "web").unwrap().as_deref(),
        Some("网页正文")
    );
    assert_eq!(
        db.document("article2", "sum").unwrap().as_deref(),
        Some("摘要二")
    );

    // Opening the library through another connection must also use the cache.
    drop(db);
    let db = Db::open(&home).unwrap();
    for id in ["article1", "article2", "article1"] {
        fetch_article(&mut client, &db, id, 0).unwrap();
        assert!(db.document(id, "full").unwrap().is_none());
    }
    assert_eq!(
        log.lock().unwrap().as_slice(),
        ["/api/fulltext?f=pub", "/api/fulltext?id=article1"]
    );
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn foreground_and_warm_loads_share_one_catalog_and_one_body_request() {
    let (server, log) = member_server();
    let home = tests::tmp();
    let db = Db::open(&home).unwrap();
    db.set_meta("role", "member").unwrap();
    let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
    let mut worker = client.clone();
    let worker_db = Db::open(&home).unwrap();
    let barrier = &Barrier::new(2);
    std::thread::scope(|scope| {
        let background = scope.spawn(move || {
            let ready = std::cell::Cell::new(false);
            barrier.wait();
            warm_articles(
                &mut worker,
                &worker_db,
                &["article1".into()],
                0,
                || true,
                |id, docs| {
                    assert_eq!(id, "article1");
                    assert_eq!(docs[&(id.to_owned(), "web".into())], "网页正文");
                    ready.set(true);
                },
            );
            assert!(ready.get());
        });
        barrier.wait();
        fetch_article(&mut client, &db, "article1", 0).unwrap();
        assert_eq!(
            db.document("article1", "web").unwrap().as_deref(),
            Some("网页正文")
        );
        background.join().unwrap();
    });
    assert_eq!(
        log.lock().unwrap().as_slice(),
        ["/api/fulltext?f=pub", "/api/fulltext?id=article1"]
    );
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn explicit_admin_refresh_reloads_the_shard_and_replaces_cached_text() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let server = spawn(move |req| {
        let mut calls = seen.lock().unwrap();
        calls.push(req.path.clone());
        match req.path.as_str() {
            "/read/pub.json" => HttpResp::json(200, ADMIN_CATALOG),
            "/api/auth?op=readerkey" => HttpResp::json(200, r#"{"key":"fixture-key"}"#),
            "/read/g2.bin" => {
                let rev = calls.iter().filter(|p| *p == "/read/g2.bin").count() as u8;
                let data = serde_json::json!({"article1":{"web":{"html":format!("版本 {rev}")}}});
                let bytes = crate::reader::encrypt_shard(
                    data.to_string().as_bytes(),
                    "fixture-key",
                    [rev; 12],
                )
                .unwrap();
                HttpResp::bytes(200, "application/octet-stream", bytes)
            }
            _ => HttpResp::json(404, "{}"),
        }
    });
    let home = tests::tmp();
    let db = Db::open(&home).unwrap();
    db.set_meta("role", "admin").unwrap();
    let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
    fetch_article(&mut client, &db, "article1", 0).unwrap();
    fetch_article(&mut client, &db, "article1", 0).unwrap();
    assert_eq!(
        db.document("article1", "web").unwrap().as_deref(),
        Some("版本 1")
    );
    refresh_article(&mut client, &db, "article1", 0).unwrap();
    fetch_article(&mut client, &db, "article1", 0).unwrap();
    assert_eq!(
        db.document("article1", "web").unwrap().as_deref(),
        Some("版本 2")
    );
    let calls = log.lock().unwrap();
    assert_eq!(calls.iter().filter(|p| *p == "/read/g2.bin").count(), 2);
    assert!(!calls.iter().any(|p| p.starts_with("/api/fulltext")));
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

const TWO_IN_SHARD: &str = r#"{"imgs":{},"items":{
    "article1":{"tabs":["web"],"g":2},
    "article2":{"tabs":["web"],"g":2}
}}"#;
const FIRST_ONLY: &[u8] = br#"{"article1":{"web":"first"}}"#;

fn shard_response(data: &[u8], rev: u8) -> HttpResp {
    let bytes = crate::reader::encrypt_shard(data, "fixture-key", [rev; 12]).unwrap();
    HttpResp::bytes(200, "application/octet-stream", bytes)
}

#[test]
fn missing_article_refreshes_the_batch_and_disk_shard_before_falling_back() {
    for published in [true, false] {
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        let server = spawn(move |req| {
            let mut calls = seen.lock().unwrap();
            calls.push(req.path.clone());
            match req.path.as_str() {
                "/read/pub.json" => HttpResp::json(200, TWO_IN_SHARD),
                "/read/g2.bin" => match calls.iter().filter(|p| *p == "/read/g2.bin").count() {
                    1 => shard_response(FIRST_ONLY, 1),
                    2 if published => shard_response(
                        br#"{"article1":{"web":"first"},"article2":{"web":"second"}}"#,
                        2,
                    ),
                    _ => shard_response(FIRST_ONLY, 3),
                },
                "/api/fulltext?id=article2" => HttpResp::json(200, r#"{"web":"fallback"}"#),
                _ => HttpResp::json(404, "{}"),
            }
        });
        let home = tests::tmp();
        let db = Db::open(&home).unwrap();
        db.set_meta("role", "admin").unwrap();
        db.set_meta("reader_key", "fixture-key").unwrap();
        let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
        let mut batch = ReaderBatch::new(&mut client, &db, false);
        batch
            .fetch(&mut client, &db, "article1", 0, false, |_| {})
            .unwrap();
        let first = cache_read(&db, "g2.bin").unwrap();
        batch
            .fetch(&mut client, &db, "article2", 0, false, |_| {})
            .unwrap();
        fetch_article(&mut client, &db, "article2", 0).unwrap();
        assert_eq!(
            db.document("article2", "web").unwrap().as_deref(),
            Some(if published { "second" } else { "fallback" })
        );
        assert_eq!(cache_read(&db, "g2.bin").unwrap() != first, published);
        let mut expected = vec!["/read/pub.json", "/read/g2.bin", "/read/g2.bin"];
        if !published {
            expected.push("/api/fulltext?id=article2");
        }
        assert_eq!(log.lock().unwrap().as_slice(), expected);
        drop(db);
        let _ = std::fs::remove_dir_all(home);
    }
}

#[test]
fn invalid_refreshes_preserve_the_previous_shard_and_article() {
    use std::sync::atomic::{AtomicU8, Ordering};
    let revision = AtomicU8::new(0);
    let server = spawn(move |req| match req.path.as_str() {
        "/read/pub.json" => HttpResp::json(200, ADMIN_CATALOG),
        "/read/g2.bin" => match revision.fetch_add(1, Ordering::Relaxed) {
            0 => shard_response(FIRST_ONLY, 1),
            1 => HttpResp::bytes(200, "application/octet-stream", vec![0; 3]),
            2 => shard_response(b"not json", 2),
            3 => shard_response(br#"{"web":"unkeyed"}"#, 3),
            4 => shard_response(br#"{"article1":{"web":" "}}"#, 4),
            _ => HttpResp::json(503, "{}"),
        },
        _ => HttpResp::json(404, "{}"),
    });
    let home = tests::tmp();
    let db = Db::open(&home).unwrap();
    db.set_meta("role", "admin").unwrap();
    db.set_meta("reader_key", "fixture-key").unwrap();
    let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
    fetch_article(&mut client, &db, "article1", 0).unwrap();
    let initial = cache_read(&db, "g2.bin").unwrap();
    for _ in 0..5 {
        assert!(refresh_article(&mut client, &db, "article1", 0).is_err());
        assert_eq!(cache_read(&db, "g2.bin").unwrap(), initial);
        assert_eq!(cache_read(&db, "g2.json").unwrap(), FIRST_ONLY);
        fetch_article(&mut client, &db, "article1", 0).unwrap();
        assert_eq!(
            db.document("article1", "web").unwrap().as_deref(),
            Some("first")
        );
    }
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn failed_prefetch_without_cache_is_not_repeated_on_open_and_manual_retry_works() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let online = Arc::new(AtomicBool::new(false));
    let status = online.clone();
    let server = spawn(move |req| {
        seen.lock().unwrap().push(req.path.clone());
        if !status.load(Ordering::Relaxed) {
            return HttpResp::json(503, "{}");
        }
        match req.path.as_str() {
            "/api/auth?op=me" => {
                HttpResp::json(200, r#"{"user":{"username":"reader","role":"member"}}"#)
            }
            "/api/fulltext?f=pub" => HttpResp::json(200, MEMBER_CATALOG),
            "/api/fulltext?id=article1" => HttpResp::json(200, r#"{"web":"retried"}"#),
            _ => HttpResp::json(404, "{}"),
        }
    });
    let home = tests::tmp();
    let db = Db::open(&home).unwrap();
    let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
    warm_articles(
        &mut client,
        &db,
        &["article1".into()],
        0,
        || true,
        |_, _| panic!("no cached article"),
    );
    assert!(fetch_article(&mut client, &db, "article1", 0).is_err());
    assert_eq!(
        log.lock().unwrap().as_slice(),
        [
            "/api/auth?op=me",
            "/api/fulltext?f=pub",
            "/read/pub.json",
            "/api/fulltext?id=article1"
        ]
    );
    online.store(true, Ordering::Relaxed);
    refresh_article(&mut client, &db, "article1", 0).unwrap();
    fetch_article(&mut client, &db, "article1", 0).unwrap();
    assert_eq!(
        db.document("article1", "web").unwrap().as_deref(),
        Some("retried")
    );
    assert_eq!(log.lock().unwrap().len(), 7);
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn failed_shard_download_does_not_mask_another_article_cached_offline() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let server = spawn(move |req| {
        seen.lock().unwrap().push(req.path.clone());
        match req.path.as_str() {
            "/read/pub.json" => HttpResp::json(200, TWO_IN_SHARD),
            _ => HttpResp::json(503, "{}"),
        }
    });
    for encrypted in [false, true] {
        let home = tests::tmp();
        let db = Db::open(&home).unwrap();
        db.set_meta("role", "admin").unwrap();
        let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
        pull_pub(&mut client, &db, "admin").unwrap();
        if encrypted {
            db.set_meta("reader_key", "fixture-key").unwrap();
            cache_write(&db, "g2.json", b"corrupt");
            cache_write(
                &db,
                "g2.bin",
                &crate::reader::encrypt_shard(FIRST_ONLY, "fixture-key", [1; 12]).unwrap(),
            );
        } else {
            cache_write(&db, "g2.json", FIRST_ONLY);
        }
        log.lock().unwrap().clear();
        assert!(fetch_article(&mut client, &db, "article2", 0).is_err());
        assert!(fetch_article(&mut client, &db, "article2", 0).is_err());
        fetch_article(&mut client, &db, "article1", 0).unwrap();
        assert_eq!(
            db.document("article1", "web").unwrap().as_deref(),
            Some("first")
        );
        assert_eq!(cache_read(&db, "g2.json").unwrap(), FIRST_ONLY);
        assert_eq!(
            log.lock().unwrap().as_slice(),
            [if encrypted {
                "/read/g2.bin"
            } else {
                "/api/auth?op=readerkey"
            }]
        );
        drop(db);
        let _ = std::fs::remove_dir_all(home);
    }
}

#[test]
fn background_queues_never_fetch_the_source_but_foreground_can_after_a_miss() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let visits = Arc::new(AtomicUsize::new(0));
    let count = visits.clone();
    let publisher = spawn(move |_| {
        count.fetch_add(1, Ordering::Relaxed);
        let html = format!(
            "<html><body><article>{}</article></body></html>",
            "publisher article ".repeat(20)
        );
        HttpResp::bytes(200, "text/html", html.into_bytes())
    });
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let server = spawn(move |req| match req.path.as_str() {
        "/api/fulltext?f=pub" => HttpResp::json(200, r#"{"items":{},"imgs":{}}"#),
        "/api/fulltext?id=article1" => {
            count.fetch_add(1, Ordering::Relaxed);
            HttpResp::json(200, "{}")
        }
        _ => HttpResp::json(404, "{}"),
    });
    let home = tests::tmp();
    let db = Db::open(&home).unwrap();
    db.set_meta("role", "member").unwrap();
    db.replace_feed(
        &crate::model::parse_feed_value(&serde_json::json!({
            "items":[{"id":"article1", "url": publisher.url}]
        }))
        .unwrap(),
    )
    .unwrap();
    let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
    warm_articles(
        &mut client,
        &db,
        &["article1".into()],
        0,
        || true,
        |_, _| panic!("no cached article"),
    );
    assert_eq!(
        precache_reading_order(&mut client, &db, &[], 1, 0, |_, _, _| {}).unwrap(),
        0
    );
    assert_eq!(visits.load(Ordering::Relaxed), 0);
    let mut ready = false;
    open_article(&mut client, &db, "article1", 0, |docs| {
        ready = docs[&("article1".into(), "web".into())].contains("publisher article");
    })
    .unwrap();
    assert!(ready);
    fetch_article(&mut client, &db, "article1", 0).unwrap();
    assert_eq!(visits.load(Ordering::Relaxed), 1);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn reconnect_posts_only_the_unacknowledged_batch_and_does_not_load_the_feed() {
    use crate::model::TodoOp;
    let counts = Arc::new(Mutex::new(Vec::new()));
    let requests = counts.clone();
    let server = spawn(move |req| {
        if req.path != "/api/todo" || req.method != "POST" {
            return HttpResp::json(500, "{}");
        }
        let v: serde_json::Value = serde_json::from_str(&req.body).unwrap();
        let mut sizes = requests.lock().unwrap();
        sizes.push(v["ops"].as_array().unwrap().len());
        if sizes.len() == 2 {
            return HttpResp::json(200, r#"{"ok":false}"#);
        }
        HttpResp::json(200, r#"{"ok":true}"#)
    });
    let home = tests::tmp();
    let db = Db::open(&home).unwrap();
    let feed = parse_feed(include_str!("../../fixtures/sample_items.json")).unwrap();
    let item = crate::store::draft_from_item(&feed.items[0]);
    let id = item.id.clone();
    db.enqueue_todo(&TodoOp::Add { item }).unwrap();
    for i in 0..TODO_BATCH {
        db.enqueue_todo(&TodoOp::Status {
            id: id.clone(),
            status: if i % 2 == 0 { "done" } else { "todo" }.into(),
        })
        .unwrap();
    }
    let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
    assert!(flush_outbox(&mut client, &db).is_err());
    assert_eq!(db.outbox().unwrap().len(), 1);
    drop(db);
    let again = Db::open(&home).unwrap();
    assert_eq!(flush_outbox(&mut client, &again).unwrap(), 1);
    assert_eq!(flush_outbox(&mut client, &again).unwrap(), 0);
    assert!(!again.has_pending().unwrap());
    assert_eq!(*counts.lock().unwrap(), [TODO_BATCH, 1, 1]);
    drop(again);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn first_login_reuses_verified_identity_and_mismatched_sessions_cannot_upload() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let requests = log.clone();
    let server = spawn(move |req| {
        requests.lock().unwrap().push(req.path.clone());
        match req.path.as_str() {
            "/api/auth?op=login" => HttpResp::json(
                200,
                r#"{"user":{"username":"reader","role":"member","status":"active"}}"#,
            ),
            "/api/auth?op=me" => HttpResp::json(
                200,
                r#"{"user":{"username":"other","role":"member","status":"active"}}"#,
            ),
            "/api/feed?f=items" => {
                HttpResp::json(200, include_str!("../../fixtures/sample_items.json"))
            }
            "/api/fulltext?f=pub" => HttpResp::json(200, MEMBER_CATALOG),
            _ => HttpResp::json(200, "{}"),
        }
    });
    let home = tests::tmp();
    let db = Db::open(&home).unwrap();
    let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
    let account = login(&mut client, "reader", "mock").unwrap();
    db.set_meta("username", &account.username).unwrap();
    let result = sync_account(&mut client, &db, account, |_| {});
    assert!(result.online && !result.unauthorized);
    assert!(!std::mem::take(&mut *log.lock().unwrap())
        .iter()
        .any(|p| p.ends_with("op=me")));
    db.set_read("ab32ee925d", true, 10, "manual").unwrap();
    assert!(sync_all(&mut client, &db, 0, 0, false).unauthorized);
    assert!(db.has_pending().unwrap());
    assert_eq!(*log.lock().unwrap(), ["/api/auth?op=me"]);
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}
