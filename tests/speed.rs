use std::time::Instant;

use daily_feed::html::{parse_html, parse_html_cached};
use daily_feed::model::{parse_item, ParsedFeed};
use daily_feed::store::Db;

fn tmp() -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!(
        "df-speed-{}-{}",
        std::process::id(),
        daily_feed::paths::now_ms()
    ));
    let _ = std::fs::remove_dir_all(&p);
    p
}

fn library(n: usize) -> ParsedFeed {
    let mut items = Vec::new();
    for i in 0..n {
        items.push(
            parse_item(&serde_json::json!({
                "id": format!("id{i:04}aa"),
                "date": "2026-12-18",
                "title": format!("标题 {i}"),
                "source": "links",
                "type": "article",
                "takeaway": "一段摘要，用来模拟推荐卡片。",
                "body": "x".repeat(400)
            }))
            .unwrap(),
        );
    }
    ParsedFeed {
        updated: "now".into(),
        sources: vec![],
        topics: vec![],
        items,
    }
}

#[test]
fn read_speed_benchmarks() {
    let home = tmp();
    let db = Db::open(&home).unwrap();
    let feed = library(1000);
    db.replace_feed(&feed).unwrap();
    for i in 0..40 {
        db.put_document(
            &format!("id{i:04}aa"),
            "sum",
            &format!("<h2>标题</h2><p>{}</p>", "正文".repeat(80)),
        )
        .unwrap();
    }

    let before = Instant::now();
    let heavy = db.load_items().unwrap();
    let heavy_ms = before.elapsed();
    let after = Instant::now();
    let cards = db.load_feed_cards().unwrap();
    let card_ms = after.elapsed();
    assert_eq!(heavy.len(), 1000);
    assert_eq!(cards.len(), 1000);
    assert!(card_ms.as_millis() < 500, "warm card load {card_ms:?}");

    let rows: Vec<(String, String, String)> = (0..1000)
        .map(|i| {
            (
                format!("id{i:04}aa"),
                "检索".into(),
                format!("检索文本 {i}"),
            )
        })
        .collect();
    let sync_start = Instant::now();
    let wrote = db.put_documents(&rows).unwrap();
    let sync_ms = sync_start.elapsed();
    assert_eq!(wrote, 1000);
    assert!(sync_ms.as_secs() < 5, "transactional upsert {sync_ms:?}");

    let body = format!("<h2>缓存文章</h2><p>{}</p>", "段落内容。".repeat(120));
    let cold = Instant::now();
    let _ = parse_html(&body);
    let cold_ms = cold.elapsed();
    let _ = parse_html_cached("bench-article", &body);
    let warm = Instant::now();
    let _ = parse_html_cached("bench-article", &body);
    let warm_ms = warm.elapsed();
    assert!(warm_ms.as_millis() < 5, "cached article open {warm_ms:?}");

    let shard_start = Instant::now();
    let mut shard_rows = Vec::new();
    for i in 0..24 {
        shard_rows.push((
            format!("id{i:04}aa"),
            "full".into(),
            format!("<p>分片正文 {i}</p>"),
        ));
    }
    db.put_documents(&shard_rows).unwrap();
    let shard_ms = shard_start.elapsed();

    eprintln!(
        "speed before_load_items_ms={} after_card_load_ms={} sync_1000_ms={} cold_parse_us={} cached_open_us={} shard_batch_ms={}",
        heavy_ms.as_millis(),
        card_ms.as_millis(),
        sync_ms.as_millis(),
        cold_ms.as_micros(),
        warm_ms.as_micros(),
        shard_ms.as_micros()
    );
    let _ = std::fs::remove_dir_all(home);
}
