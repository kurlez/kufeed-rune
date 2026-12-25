//! Failure modes behind duplicated articles and readers without a body.
//! Each test describes one way the local library could drift from the server.
use super::*;
use crate::api::mock::{spawn, HttpResp};
use crate::api::CookieJar;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

fn library(role: &str) -> (std::path::PathBuf, Db) {
    let home = tests::tmp();
    let db = Db::open(&home).unwrap();
    db.set_meta("role", role).unwrap();
    (home, db)
}

fn client(url: &str) -> Client {
    Client::new(url, CookieJar::default()).unwrap()
}

fn encrypted(data: &str, key: &str) -> HttpResp {
    HttpResp::bytes(
        200,
        "application/octet-stream",
        crate::reader::encrypt_shard(data.as_bytes(), key, [9; 12]).unwrap(),
    )
}

#[test]
fn a_feed_that_suddenly_has_no_items_keeps_the_library() {
    let (home, db) = library("member");
    let mut stats = SyncStats::default();
    pull_feed(&db, r#"{"updated":"1","items":[{"id":"article1","title":"一"}]}"#, &mut stats).unwrap();
    db.put_document("article1", "full", "正文").unwrap();
    assert!(pull_feed(&db, r#"{"updated":"2","items":[]}"#, &mut stats).is_err());
    assert_eq!(db.load_feed_cards().unwrap().len(), 1);
    assert!(db.document("article1", "full").unwrap().is_some());
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn an_article_missing_from_one_snapshot_keeps_its_body_for_the_next() {
    let (home, db) = library("member");
    let mut stats = SyncStats::default();
    let both = r#"{"updated":"1","items":[{"id":"article1","title":"一"},{"id":"article2","title":"二"}]}"#;
    pull_feed(&db, both, &mut stats).unwrap();
    db.put_document("article1", "full", "正文").unwrap();
    pull_feed(&db, r#"{"updated":"2","items":[{"id":"article2","title":"二"}]}"#, &mut stats).unwrap();
    assert_eq!(db.load_feed_cards().unwrap().len(), 1);
    pull_feed(&db, both, &mut stats).unwrap();
    assert_eq!(db.document("article1", "full").unwrap().as_deref(), Some("正文"));
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn feed_write_survives_another_connection_writing_first() {
    let (home, db) = library("member");
    let mut stats = SyncStats::default();
    let feed = |rev: usize| {
        let items: Vec<_> = (0..300)
            .map(|i| serde_json::json!({"id":format!("item{i:04}"),"title":format!("{i} 版本 {rev}")}))
            .collect();
        serde_json::json!({"updated":rev.to_string(),"items":items}).to_string()
    };
    pull_feed(&db, &feed(0), &mut stats).unwrap();
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let other = Db::open(&home).unwrap();
            let mut n = 0;
            while !stop.load(Ordering::Relaxed) {
                n += 1;
                other.set_meta("noise", &n.to_string()).unwrap();
            }
        });
        let results: Vec<_> = (1..40).map(|rev| pull_feed(&db, &feed(rev), &mut stats)).collect();
        stop.store(true, Ordering::Relaxed);
        let failed: Vec<_> = results.into_iter().filter_map(Result::err).collect();
        assert!(failed.is_empty(), "{} failed: {}", failed.len(), failed[0]);
    });
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn extracting_the_page_adds_a_web_version_beside_an_existing_translation() {
    let publisher = spawn(|_| {
        let html = format!("<article>{}</article>", "publisher article ".repeat(20));
        HttpResp::bytes(200, "text/html", html.into_bytes())
    });
    let (home, db) = library("member");
    db.put_document("article1", "full", "译文").unwrap();
    fetch_external_article(&mut client(&publisher.url), &db, "article1", &publisher.url, 0).unwrap();
    assert!(db.document("article1", "web").unwrap().is_some());
    assert_eq!(db.document("article1", "full").unwrap().as_deref(), Some("译文"));
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_rotated_reader_key_is_replaced_without_losing_the_old_one_on_failure() {
    let online = Arc::new(AtomicBool::new(false));
    let ready = online.clone();
    let server = spawn(move |req| match req.path.as_str() {
        "/read/pub.json" => HttpResp::json(200, r#"{"imgs":{},"items":{"article1":{"tabs":["full"],"g":2}}}"#),
        "/read/g2.bin" => encrypted(r#"{"article1":{"full":"正文"}}"#, "new-key"),
        "/api/auth?op=readerkey" if ready.load(Ordering::Relaxed) => HttpResp::json(200, r#"{"key":"new-key"}"#),
        _ => HttpResp::json(503, "{}"),
    });
    let (home, db) = library("admin");
    db.set_meta("reader_key", "old-key").unwrap();
    let mut client = client(&server.url);
    assert!(refresh_article(&mut client, &db, "article1", 0).is_err());
    assert_eq!(db.meta("reader_key").unwrap().as_deref(), Some("old-key"));
    online.store(true, Ordering::Relaxed);
    refresh_article(&mut client, &db, "article1", 0).unwrap();
    assert_eq!(db.document("article1", "full").unwrap().as_deref(), Some("正文"));
    assert_eq!(db.meta("reader_key").unwrap().as_deref(), Some("new-key"));
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn opening_an_article_newer_than_the_catalog_refreshes_the_catalog_once() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let server = spawn(move |req| {
        let mut calls = seen.lock().unwrap();
        calls.push(req.path.clone());
        if req.path != "/read/pub.json" {
            return HttpResp::json(404, "{}");
        }
        if calls.len() == 1 {
            HttpResp::json(200, r#"{"imgs":{},"items":{}}"#)
        } else {
            HttpResp::json(200, r#"{"imgs":{},"items":{"article1":{"tabs":["sum"],"sum":"摘要"}}}"#)
        }
    });
    let (home, db) = library("admin");
    let mut client = client(&server.url);
    pull_pub(&mut client, &db, "admin").unwrap();
    fetch_article(&mut client, &db, "article1", 0).unwrap();
    assert_eq!(db.document("article1", "sum").unwrap().as_deref(), Some("摘要"));
    fetch_article(&mut client, &db, "article1", 0).unwrap();
    let calls = log.lock().unwrap();
    assert_eq!(calls.iter().filter(|p| *p == "/read/pub.json").count(), 2, "{calls:?}");
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_version_the_server_does_not_have_is_not_requested_on_every_open() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let server = spawn(move |req| match req.path.as_str() {
        "/api/fulltext?f=pub" => {
            HttpResp::json(200, r#"{"imgs":{},"items":{"article1":{"tabs":["sum","full"]}}}"#)
        }
        "/api/fulltext?id=article1" => {
            count.fetch_add(1, Ordering::Relaxed);
            HttpResp::json(200, r#"{"full":"译文和原文"}"#)
        }
        _ => HttpResp::json(404, "{}"),
    });
    let (home, db) = library("member");
    let mut client = client(&server.url);
    for _ in 0..3 {
        fetch_article(&mut client, &db, "article1", 0).unwrap();
    }
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(precache_reading_order(&mut client, &db, &["article1".into()], 1, 0, |_, _, _| {}).unwrap(), 1);
    refresh_article(&mut client, &db, "article1", 0).unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 2, "a manual sync always asks again");
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn one_rejected_queue_does_not_block_the_others() {
    let server = spawn(|req| match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/read") => HttpResp::json(503, "{}"),
        ("POST", "/api/todo") => HttpResp::json(200, r#"{"ok":true}"#),
        _ => HttpResp::json(404, "{}"),
    });
    let (home, db) = library("member");
    db.set_read("article1", true, 10, "manual").unwrap();
    let feed = parse_feed(include_str!("../../fixtures/sample_items.json")).unwrap();
    db.enqueue_todo(&crate::model::TodoOp::Add { item: crate::store::draft_from_item(&feed.items[0]) }).unwrap();
    assert!(flush_outbox(&mut client(&server.url), &db).is_err());
    let left: Vec<_> = db.outbox().unwrap().into_iter().map(|row| row.kind).collect();
    assert_eq!(left, ["read"]);
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn an_expired_session_is_renewed_during_an_open_and_saved_for_the_next_request() {
    let renewals = Arc::new(AtomicUsize::new(0));
    let count = renewals.clone();
    let server = spawn(move |req| {
        let cookie = req.headers.get("cookie").cloned().unwrap_or_default();
        let fresh = cookie.contains("access=new");
        match req.path.as_str() {
            // The refresh token is single use, as rotating session servers require.
            "/api/auth?op=refresh" if cookie.contains("refresh=1") => {
                count.fetch_add(1, Ordering::Relaxed);
                let mut resp = HttpResp::json(200, r#"{"ok":true}"#);
                resp.headers.push(("set-cookie".into(), "access=new; Path=/".into()));
                resp.headers.push(("set-cookie".into(), "refresh=2; Path=/".into()));
                resp
            }
            _ if !fresh => HttpResp::json(401, r#"{"error":"登录已过期"}"#),
            "/api/auth?op=me" => HttpResp::json(200, r#"{"user":{"username":"reader","role":"member"}}"#),
            "/api/fulltext?f=pub" => HttpResp::json(200, r#"{"imgs":{},"items":{"article1":{"tabs":["full"]}}}"#),
            "/api/fulltext?id=article1" => HttpResp::json(200, r#"{"full":"正文"}"#),
            _ => HttpResp::json(404, "{}"),
        }
    });
    let (home, db) = library("member");
    let mut old = CookieJar::default();
    old.ingest("access=old; Path=/", "127.0.0.1", false);
    old.ingest("refresh=1; Path=/", "127.0.0.1", false);
    let path = home.join("session.cookies.json");
    old.save(&path).unwrap();
    let mut first = Client::new(&server.url, old.clone()).unwrap();
    fetch_article(&mut first, &db, "article1", 0).unwrap();
    assert_eq!(db.document("article1", "full").unwrap().as_deref(), Some("正文"));

    // A second worker started with the old cookies must reuse the saved session.
    let mut second = Client::new(&server.url, old).unwrap();
    refresh_article(&mut second, &db, "article1", 0).unwrap();
    assert_eq!(renewals.load(Ordering::Relaxed), 1);
    assert_eq!(CookieJar::load(&path), second.jar);
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_late_renewal_cannot_undo_a_sign_out() {
    let (home, db) = library("member");
    let path = home.join("session.cookies.json");
    let mut jar = CookieJar::default();
    jar.ingest("access=old; Path=/", "127.0.0.1", false);
    jar.save(&path).unwrap();
    let gone = path.clone();
    // The user signs out while the refresh request is on its way.
    let server = spawn(move |req| {
        if req.path == "/api/auth?op=refresh" {
            std::fs::remove_file(&gone).unwrap();
            let mut resp = HttpResp::json(200, r#"{"ok":true}"#);
            resp.headers.push(("set-cookie".into(), "access=new; Path=/".into()));
            return resp;
        }
        HttpResp::json(401, "{}")
    });
    let mut client = Client::new(&server.url, jar).unwrap();
    assert!(refresh_article(&mut client, &db, "article1", 0).is_err());
    assert!(!path.exists());
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_creator_snapshot_requested_before_an_edit_cannot_replace_it() {
    let (home, db) = library("admin");
    let old = r#"{"ideas":[{"id":"i1","angle":"旧角度","status":"pooled"}],"tasks":[]}"#;
    let edited = r#"{"ideas":[{"id":"i1","angle":"新角度","status":"pooled"}],"tasks":[]}"#;
    let other = home.clone();
    let server = spawn(move |_| {
        // An edit finishes while this older snapshot is still downloading.
        let db = Db::open(&other).unwrap();
        db.save_creator_edit(edited).unwrap();
        HttpResp::json(200, old)
    });
    let mut client = client(&server.url);
    assert_eq!(pull_creator(&mut client, &db).unwrap().ideas[0].angle, "新角度");
    assert!(db.meta("creator_state").unwrap().unwrap().contains("新角度"));
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_failed_feed_save_still_uploads_the_users_changes() {
    let server = spawn(|req| match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/api/todo") => HttpResp::json(200, r#"{"ok":true}"#),
        ("GET", path) if path.contains("feed") || path.contains("items") => {
            HttpResp::json(200, r#"{"updated":"2","items":[]}"#)
        }
        _ => HttpResp::json(404, "{}"),
    });
    let (home, db) = library("member");
    let feed = parse_feed(include_str!("../../fixtures/sample_items.json")).unwrap();
    db.enqueue_todo(&crate::model::TodoOp::Add { item: crate::store::draft_from_item(&feed.items[0]) }).unwrap();
    let account = Account { username: "reader".into(), role: "member".into(), status: String::new() };
    sync_account(&mut client(&server.url), &db, account, |_| {});
    assert!(db.outbox().unwrap().is_empty());
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_failed_open_reports_the_server_error_not_the_fallback() {
    let site = spawn(|_| HttpResp::json(404, "{}"));
    let server = spawn(|req| match req.path.as_str() {
        "/api/fulltext?f=pub" => HttpResp::json(200, r#"{"imgs":{},"items":{"article1":{"tabs":["full"]}}}"#),
        _ => HttpResp::json(503, "{}"),
    });
    let (home, db) = library("member");
    let feed = serde_json::json!({"updated":"1","items":[{"id":"article1","title":"一","url":site.url}]});
    pull_feed(&db, &feed.to_string(), &mut SyncStats::default()).unwrap();
    let error = open_article(&mut client(&server.url), &db, "article1", 0, |_| {}).unwrap_err();
    assert!(error.contains("503"), "{error}");
    drop(db);
    let _ = std::fs::remove_dir_all(home);
}
