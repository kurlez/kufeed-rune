use daily_feed::html::{extract_plain_html_text, parse_html};
use daily_feed::model::{parse_feed, parse_item, parse_reader_doc, parse_tabs, parse_topic_with_id};
use daily_feed::reader::{
    decrypt_shard, encrypt_shard, gated_docs, looks_like_pub, parse_pub, slice_image,
};
use serde_json::Value;

fn sample(name: &str) -> Value {
    let path = format!("tests/fixtures/web/{name}");
    let text = std::fs::read_to_string(path).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn html_of(sample: &Value, path: &[&str]) -> String {
    let mut cur = sample;
    for key in path {
        cur = cur.get(*key).unwrap();
    }
    parse_reader_doc(cur).unwrap().html
}

#[test]
fn sample_articles_keep_every_heading_and_paragraph() {
    let files = [
        "01-bilingual-long-with-images.json",
        "02-hn-with-featured-comments.json",
        "03-chinese-wechat-article.json",
        "04-video-item-with-full-transcript.json",
        "05-x-video-with-comments.json",
    ];
    for file in files {
        let data = sample(file);
        for (label, html) in reader_htmls(&data) {
            let doc = parse_html(&html);
            assert!(
                !doc.blocks.is_empty(),
                "{file} {label} produced no blocks"
            );
            let visible = doc.visible_text();
            assert!(!visible.trim().is_empty(), "{file} {label} visible text empty");
            for needle in doc.headings_and_paragraphs() {
                assert!(
                    visible.contains(&needle),
                    "{file} {label} dropped paragraph/heading: {needle}"
                );
            }
            let plain = extract_plain_html_text(&html);
            let vis_chars = visible.chars().filter(|c| !c.is_whitespace()).count();
            let plain_chars = plain.chars().filter(|c| !c.is_whitespace()).count();
            if plain_chars > 0 {
                let ratio = vis_chars as f64 / plain_chars as f64;
                assert!(
                    ratio >= 0.98,
                    "{file} {label} visible ratio {ratio:.3} ({vis_chars}/{plain_chars})"
                );
            }
        }
    }
}

fn reader_htmls(data: &Value) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if let Some(pub_entry) = data.get("pub_entry (from read/pub.json or /api/fulltext?f=pub -> items[id])") {
        if pub_entry.get("sum").is_some() {
            out.push(("sum", html_of(data, &["pub_entry (from read/pub.json or /api/fulltext?f=pub -> items[id])", "sum"])));
        }
    }
    if let Some(gated) = data.get("gated_entry (decrypted read/g<N>.bin [id], = /api/fulltext?id=<id> for members)") {
        if gated.get("full").is_some() {
            out.push(("full", html_of(data, &["gated_entry (decrypted read/g<N>.bin [id], = /api/fulltext?id=<id> for members)", "full"])));
        }
        if gated.get("web").is_some() {
            out.push(("web", html_of(data, &["gated_entry (decrypted read/g<N>.bin [id], = /api/fulltext?id=<id> for members)", "web"])));
        }
    }
    out
}

#[test]
fn sample_01_has_three_distinct_tabs_and_inline_images() {
    let data = sample("01-bilingual-long-with-images.json");
    let item = parse_item(data.get("feed_item (from /kz/items.json or /api/feed?f=items)").unwrap()).unwrap();
    assert_eq!(item.id, "e8facf02c1");
    assert_eq!(item.read_tabs, vec!["sum", "full", "web"]);
    let sum = html_of(&data, &["pub_entry (from read/pub.json or /api/fulltext?f=pub -> items[id])", "sum"]);
    let full = html_of(&data, &["gated_entry (decrypted read/g<N>.bin [id], = /api/fulltext?id=<id> for members)", "full"]);
    let web = html_of(&data, &["gated_entry (decrypted read/g<N>.bin [id], = /api/fulltext?id=<id> for members)", "web"]);
    assert!(parse_html(&sum).visible_text().contains("核心观点"));
    assert!(parse_html(&full).visible_text().contains("中文译文"));
    assert!(parse_html(&web).image_keys().len() >= 10);
    assert!(parse_html(&full).image_keys().len() >= 10);
}

#[test]
fn sample_02_parses_featured_comments_and_topic() {
    let data = sample("02-hn-with-featured-comments.json");
    let item = parse_item(data.get("feed_item (from /kz/items.json or /api/feed?f=items)").unwrap()).unwrap();
    let comments = item.comments.expect("comments");
    assert_eq!(comments.picks.len(), 4);
    assert!(comments.gist.contains("WeLib"));
    assert!(comments.picks[0].zh.contains("WeLib"));
    let topic = parse_topic_with_id(
        data.get("topic_meta (topics[topicId])").unwrap(),
        "annas-archive-shutdown",
    )
    .unwrap();
    assert_eq!(topic.id, "annas-archive-shutdown");
    assert_eq!(item.topic_ids, vec!["annas-archive-shutdown".to_string()]);
}

#[test]
fn sample_06_has_no_reader_and_wechat_links() {
    let data = sample("06-wechat-no-reader-version.json");
    let item = parse_item(data.get("feed_item (from /kz/items.json or /api/feed?f=items)").unwrap()).unwrap();
    assert!(!item.has_reader());
    assert!(item.mp.contains("mp.weixin.qq.com"));
    assert!(item.weread.contains("weread.qq.com"));
}

#[test]
fn member_and_admin_payloads_parse_without_dropping_web() {
    let member = parse_tabs(r#"{"full":{"html":"<p>F</p>"},"web":{"html":"<p>W</p>"}}"#).unwrap();
    assert_eq!(member.len(), 2);
    assert_eq!(member[0].0, "full");
    assert_eq!(member[1].0, "web");
    let pub_json = r#"{"v":1,"imgs":{"abc":[1,0,4,10,10,"w"]},"items":{"e8":{"tabs":["sum","web"],"g":0,"sum":{"html":"<p>S</p>","chars":1,"mins":1,"props":{}}}}}"#;
    assert!(looks_like_pub(&serde_json::from_str(pub_json).unwrap()));
    let index = parse_pub(pub_json).unwrap();
    assert_eq!(index.items["e8"].sum.as_ref().unwrap().html, "<p>S</p>");
    assert_eq!(index.imgs["abc"].length, 4);
}

#[test]
fn admin_shard_decrypt_and_image_slice() {
    let key = "admin-reader-key";
    let gated = br#"{"e8facf02c1":{"full":{"html":"<h2>Full</h2>","chars":4,"mins":1,"props":{}},"web":{"html":"<p>Web</p>","chars":3,"mins":1,"props":{}}}}"#;
    let packed = encrypt_shard(gated, key, [9u8; 12]).unwrap();
    let plain = decrypt_shard(&packed, key).unwrap();
    let v: Value = serde_json::from_slice(&plain).unwrap();
    let (full, web) = gated_docs(&v, "e8facf02c1");
    assert!(full.unwrap().html.contains("Full"));
    assert!(web.unwrap().html.contains("Web"));

    let mut shard = vec![0u8; 20];
    shard[4..8].copy_from_slice(b"WEBP");
    let img = daily_feed::reader::ImgRef {
        shard: 1,
        offset: 4,
        length: 4,
        width: 10.0,
        height: 8.0,
        mime: "w".into(),
    };
    assert_eq!(slice_image(&shard, &img).unwrap(), b"WEBP");
}

#[test]
fn feed_map_topics_attach_items_by_item_topic() {
    let feed = parse_feed(
        r#"{
          "updated":"2026-12-18 18:00 PT",
          "topics":{"annas-archive-shutdown":{"title":"Anna","updated":"2026-12-18","narrative":"综述"}},
          "items":[{"id":"85f4bae9d7","title":"Long Live","topic":"annas-archive-shutdown","date":"2026-12-17"}]
        }"#,
    )
    .unwrap();
    assert_eq!(feed.topics.len(), 1);
    assert_eq!(feed.topics[0].id, "annas-archive-shutdown");
    assert_eq!(feed.topics[0].items, vec!["85f4bae9d7".to_string()]);
}
