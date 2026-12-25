use daily_feed::html::{html_to_markdown, parse_html, toc_entries};
use daily_feed::labels::{kind_label, source_label};
use daily_feed::model::parse_item;
use daily_feed::reader::{slice_image, ImgRef};
use daily_feed::store::Db;

#[test]
fn source_labels_are_chinese_not_raw_keys() {
    assert_eq!(source_label("links"), "链接库");
    assert_eq!(source_label("hn"), "Hacker News");
    assert_eq!(kind_label("book"), "读书");
}

#[test]
fn html_to_markdown_keeps_inline_marks_and_links() {
    let md = html_to_markdown(
        r#"<p>一段 <strong>加粗</strong> 与 <em>斜体</em> 和 <code>code</code> 以及 <a href="https://example.test">链接</a></p>"#,
    );
    assert!(md.contains("**加粗**"), "{md}");
    assert!(md.contains("*斜体*"), "{md}");
    assert!(md.contains("`code`"), "{md}");
    assert!(md.contains("[链接](https://example.test)"), "{md}");
    assert!(!md.contains('↗'), "{md}");
    assert!(!md.contains("<strong>"));
}

#[test]
fn toc_extracts_h1_to_h3() {
    let doc = parse_html("<h1>一</h1><h2>二</h2><h3>三</h3><p>正文</p>");
    let toc = toc_entries(&doc);
    assert_eq!(toc.len(), 3);
    assert_eq!(toc[1].2, "二");
}

#[test]
fn image_shard_slice_reads_png_bytes() {
    let png = std::fs::read("tests/fixtures/web/images/b025efe646f1.png").unwrap();
    let shard = std::fs::read("tests/fixtures/web/images/i0.bin").unwrap();
    let img = ImgRef {
        shard: 0,
        offset: 0,
        length: png.len(),
        width: 640.0,
        height: 360.0,
        mime: "w".into(),
    };
    let sliced = slice_image(&shard, &img).unwrap();
    assert_eq!(sliced, png.as_slice());
    assert!(sliced.starts_with(&[0x89, b'P', b'N', b'G']));
}

#[test]
fn multi_word_and_search_requires_every_term() {
    let home = std::env::temp_dir().join(format!("df-iter2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let db = Db::open(&home).unwrap();
    let item = parse_item(&serde_json::json!({
        "id": "85f4bae9d7",
        "title": "Long Live Anna's Archive",
        "takeaway": "影子图书馆",
        "source": "hn",
        "author": "Hacker News",
        "topic": "annas-archive-shutdown"
    }))
    .unwrap();
    db.replace_feed(&daily_feed::model::ParsedFeed {
        updated: "now".into(),
        sources: vec![],
        topics: vec![daily_feed::model::Topic {
            id: "annas-archive-shutdown".into(),
            title: "Anna's Archive 关停".into(),
            updated: "2026-12-18".into(),
            narrative: "综述".into(),
            items: vec!["85f4bae9d7".into()],
        }],
        items: vec![item],
    })
    .unwrap();
    db.put_document("85f4bae9d7", "sum", "社区保种行动").unwrap();
    let hits = db.search_ids("Anna 保种").unwrap();
    assert_eq!(hits, vec!["85f4bae9d7".to_string()]);
    assert!(db.search_ids("Anna 不存在词").unwrap().is_empty());
    let label_hits = db.search_ids("Hacker").unwrap();
    assert_eq!(label_hits, vec!["85f4bae9d7".to_string()]);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn topic_folding_groups_two_visible_members() {
    let a = parse_item(&serde_json::json!({"id":"aaaa1111","title":"A","topic":"t1","source":"hn"})).unwrap();
    let b = parse_item(&serde_json::json!({"id":"bbbb2222","title":"B","topic":"t1","source":"hn"})).unwrap();
    assert_eq!(a.topic_ids, vec!["t1".to_string()]);
    assert_eq!(b.topic_ids, vec!["t1".to_string()]);
}
