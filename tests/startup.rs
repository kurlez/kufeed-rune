use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use daily_feed::model::{parse_item, ParsedFeed, Topic};
use daily_feed::people::parse_people;
use daily_feed::store::Db;

fn tmp() -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!(
        "df-startup-{}-{}",
        std::process::id(),
        daily_feed::paths::now_ms()
    ));
    let _ = std::fs::remove_dir_all(&p);
    p
}

#[test]
fn old_schema_upgrades_and_large_library_stays_responsive() {
    let started = Instant::now();
    let home = tmp();
    std::fs::create_dir_all(&home).unwrap();
    {
        let conn = rusqlite::Connection::open(home.join("feed.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);
             CREATE TABLE items (
                id TEXT PRIMARY KEY, date TEXT NOT NULL DEFAULT '', title TEXT NOT NULL DEFAULT '',
                author TEXT NOT NULL DEFAULT '', source TEXT NOT NULL DEFAULT '', category TEXT NOT NULL DEFAULT '',
                takeaway TEXT NOT NULL DEFAULT '', url TEXT NOT NULL DEFAULT '', wiki_url TEXT NOT NULL DEFAULT '',
                image TEXT NOT NULL DEFAULT '', image_kind TEXT NOT NULL DEFAULT '', image_source TEXT NOT NULL DEFAULT '',
                poster TEXT NOT NULL DEFAULT '', kind TEXT NOT NULL DEFAULT '', scope TEXT NOT NULL DEFAULT '',
                access TEXT NOT NULL DEFAULT '', restricted INTEGER NOT NULL DEFAULT 0, themes TEXT NOT NULL DEFAULT '[]',
                tags TEXT NOT NULL DEFAULT '[]', topic_ids TEXT NOT NULL DEFAULT '[]', search_text TEXT NOT NULL DEFAULT '',
                raw_json TEXT NOT NULL DEFAULT '{}'
             );
             CREATE TABLE topics (id TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '', updated TEXT NOT NULL DEFAULT '', narrative TEXT NOT NULL DEFAULT '');
             CREATE TABLE topic_items (topic_id TEXT NOT NULL, item_id TEXT NOT NULL, pos INTEGER NOT NULL, PRIMARY KEY (topic_id, item_id));
             CREATE TABLE documents (item_id TEXT NOT NULL, tab TEXT NOT NULL, body TEXT NOT NULL, fetched_at INTEGER NOT NULL, PRIMARY KEY (item_id, tab));
             CREATE TABLE read_state (id TEXT PRIMARY KEY, read INTEGER NOT NULL, at INTEGER NOT NULL, how TEXT NOT NULL, dirty INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE progress (id TEXT PRIMARY KEY, t INTEGER NOT NULL, d INTEGER NOT NULL, updated_at INTEGER NOT NULL, dirty INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE todos (id TEXT PRIMARY KEY, title TEXT NOT NULL DEFAULT '', category TEXT NOT NULL DEFAULT '', date TEXT NOT NULL DEFAULT '', url TEXT NOT NULL DEFAULT '', note TEXT NOT NULL DEFAULT '', kind TEXT NOT NULL DEFAULT '', feed_id TEXT NOT NULL DEFAULT '', source TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT 'todo', deleted INTEGER NOT NULL DEFAULT 0, added_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, dirty INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE outbox (seq INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, entity TEXT NOT NULL, payload TEXT NOT NULL, created_at INTEGER NOT NULL);
             CREATE TABLE images (key TEXT PRIMARY KEY, url TEXT NOT NULL DEFAULT '', bytes INTEGER NOT NULL, last_access INTEGER NOT NULL, mime TEXT NOT NULL DEFAULT '');
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }

    let db = Db::open(&home).unwrap();
    assert_eq!(db.user_version().unwrap(), 6);

    let mut items = Vec::new();
    let mut topics = Vec::new();
    for i in 0..42 {
        topics.push(Topic {
            id: format!("topic-{i}"),
            title: format!("专题 {i}"),
            updated: "2026-12-18".into(),
            narrative: "综述".into(),
            items: Vec::new(),
        });
    }
    for i in 0..1000 {
        let topic = format!("topic-{}", i % 42);
        items.push(
            parse_item(&serde_json::json!({
                "id": format!("id{i:04}aa"),
                "date": "2026-12-18",
                "title": format!("标题 {i}"),
                "source": "links",
                "type": "article",
                "topic": topic,
                "takeaway": "摘要"
            }))
            .unwrap(),
        );
    }
    db.replace_feed(&ParsedFeed {
        updated: "now".into(),
        sources: vec![],
        topics,
        items,
    })
    .unwrap();
    for i in 0..80 {
        db.put_document(&format!("id{i:04}aa"), "sum", "<p>正文摘要</p>").unwrap();
    }
    assert_eq!(db.load_items().unwrap().len(), 1000);
    assert!(db.document("id0000aa", "sum").unwrap().is_some());

    let mut people_items = Vec::new();
    for i in 0..210 {
        people_items.push(serde_json::json!({
            "id": format!("p{i}"),
            "person": format!("人物 {i}"),
            "topic": format!("topic-{}", i % 42),
            "title": format!("观点 {i}"),
            "date": "2026-12-18"
        }));
    }
    let people_raw = serde_json::json!({
        "topics": [],
        "people": [],
        "items": people_items
    })
    .to_string();
    let people = parse_people(&people_raw).unwrap();
    assert_eq!(people.items.len(), 210);
    db.set_meta("people_json", &people_raw).unwrap();

    let home2 = home.clone();
    let barrier = Arc::new(Barrier::new(3));
    let mut joins = Vec::new();
    for _ in 0..2 {
        let home2 = home2.clone();
        let barrier = barrier.clone();
        joins.push(thread::spawn(move || {
            barrier.wait();
            let db = Db::open(&home2).unwrap();
            for _ in 0..20 {
                let _ = db.load_items().unwrap();
                let _ = db.meta("people_json").unwrap();
            }
        }));
    }
    barrier.wait();
    for join in joins {
        join.join().unwrap();
    }

    assert!(
        started.elapsed() < Duration::from_secs(5),
        "startup stress took {:?}",
        started.elapsed()
    );
    let _ = std::fs::remove_dir_all(home);
}
