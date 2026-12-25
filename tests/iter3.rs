use daily_feed::html::{apply_toc_jump, heading_offsets, parse_html, reader_font_px};
use daily_feed::labels::{header_pills, source_label};
use daily_feed::model::{is_play_progress_id, parse_duration_seconds, parse_item, progress_payload};
use daily_feed::people::parse_people;
use daily_feed::store::Db;

#[test]
fn source_label_maps_video_key_in_every_theme_surface() {
    assert_eq!(source_label("video"), "视频");
    assert_eq!(source_label(" video "), "视频");
    assert_ne!(source_label("video"), "video");
}

#[test]
fn reader_header_never_repeats_the_same_badge() {
    let hn = header_pills("hn", "Hacker News", "article");
    assert_eq!(hn.iter().filter(|p| *p == "Hacker News").count(), 1);
    let video = header_pills("video", "视频", "video");
    assert_eq!(video, vec!["视频".to_string()]);
}

#[test]
fn toc_heading_offsets_and_jump_state() {
    let doc = parse_html(
        "<h2 id=\"one\">第一节</h2><p>这里是一段用来拉开距离的正文。</p><h2 id=\"two\">第二节</h2><p>收束。</p>",
    );
    let jumps = heading_offsets(&doc, reader_font_px(1), 140.0);
    assert_eq!(jumps.len(), 2);
    assert!(jumps[0].y >= 140.0);
    assert!(jumps[1].y > jumps[0].y);
    let jumped = apply_toc_jump(&jumps, "two").expect("jump");
    let restore_y = Some(jumped);
    assert_eq!(restore_y, Some(jumps[1].y));
}

#[test]
fn reader_font_sizes_are_fifteen_to_twenty_one() {
    assert_eq!(reader_font_px(0), 15.0);
    assert_eq!(reader_font_px(1), 17.0);
    assert_eq!(reader_font_px(2), 19.0);
    assert_eq!(reader_font_px(3), 21.0);
}

#[test]
fn people_json_fixture_parses_topics_thinkers_and_viewpoints() {
    let doc = parse_people(include_str!("fixtures/web/people.json")).unwrap();
    assert!(doc.topics.iter().any(|t| t.key == "ai-models"));
    assert!(doc.people.iter().any(|p| p.name.contains("Ben Thompson") || p.id == "ben-thompson"));
    assert!(doc.items.iter().any(|it| !it.title.is_empty() && !it.gist.is_empty()));
}

#[test]
fn progress_api_only_accepts_play_id_seconds() {
    let home = std::env::temp_dir().join(format!("df-iter3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let db = Db::open(&home).unwrap();
    let video = parse_item(&serde_json::json!({
        "id": "6d4d5e1638",
        "title": "Gary Vee",
        "type": "video",
        "source": "links",
        "duration": "1:02:22",
        "play": {"id": "-lMZ1CHH6-4", "yt": "-lMZ1CHH6-4"}
    }))
    .unwrap();
    let article = parse_item(&serde_json::json!({
        "id": "e8facf02c1",
        "title": "Elad",
        "type": "article",
        "source": "links"
    }))
    .unwrap();
    db.replace_feed(&daily_feed::model::ParsedFeed {
        updated: "now".into(),
        sources: vec![],
        topics: vec![],
        items: vec![video, article],
    })
    .unwrap();
    assert!(db.set_video_progress("e8facf02c1", 120, 400).is_err());
    assert!(db.set_video_progress("-lMZ1CHH6-4", 90, 3742).is_ok());
    let rec = db.load_progress().unwrap();
    assert_eq!(rec.get("-lMZ1CHH6-4").map(|r| r.t), Some(90));
    let outbox = db.outbox().unwrap();
    assert!(outbox.iter().any(|r| r.kind == "progress" && r.entity == "-lMZ1CHH6-4"));
    assert!(outbox.iter().all(|r| r.kind != "progress" || r.entity == "-lMZ1CHH6-4"));
    let payload = progress_payload("-lMZ1CHH6-4", 90, 3742);
    assert_eq!(payload["t"], 90);
    assert_eq!(payload["d"], 3742);
    assert!(is_play_progress_id("-lMZ1CHH6-4", &["-lMZ1CHH6-4".into()]));
    assert!(!is_play_progress_id("e8facf02c1", &["-lMZ1CHH6-4".into()]));
    assert_eq!(parse_duration_seconds("1:02:22"), 3742);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn inline_markdown_emits_each_image_once() {
    let md = daily_feed::html::html_to_markdown(
        r#"<p>前文</p><p><img data-k="b025efe646f1" alt="图" class="rimg"></p><p>后文</p>"#,
    );
    assert_eq!(md.matches("img:b025efe646f1").count(), 1);
}
