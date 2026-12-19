use daily_feed::model::{
    account_from_me, apply_read_ops, apply_todo_op, parse_feed, parse_search, parse_tabs,
    parse_topics_doc, ReadOp, ReadRec, TodoDraft, TodoOp,
};
use std::collections::HashMap;

#[test]
fn sample_items_match_feed_schema() {
    let feed = parse_feed(include_str!("../fixtures/sample_items.json")).unwrap();
    assert_eq!(feed.items.len(), 3);
    let chess = feed.items.iter().find(|it| it.id == "ab32ee925d").unwrap();
    assert_eq!(chess.title, "HumanFish：给人类对局用的国际象棋评估条");
    assert_eq!(chess.source, "collison");
    assert_eq!(chess.poster, "posters/ab32ee925d.webp");
    assert!(!chess.restricted);
    let lead = feed.items.iter().find(|it| it.id == "a8b2f6f851").unwrap();
    assert!(lead.restricted);
    assert_eq!(lead.category, "监测");
    let space = feed.items.iter().find(|it| it.id == "8eda479beb").unwrap();
    assert!(space.title.contains("SpaceX"));
    assert!(space.takeaway.contains("Karpathy"));
}

#[test]
fn sample_topics_keep_narrative_and_optional_links() {
    let topics = parse_topics_doc(include_str!("../fixtures/sample_topics.json")).unwrap();
    assert_eq!(topics.len(), 2);
    assert_eq!(topics[0].id, "annas-archive-shutdown");
    assert!(topics[0].narrative.contains("Anna's Archive"));
    assert!(topics[0].items.is_empty());
    let linked = parse_topics_doc(
        r#"{"topics":[{"id":"annas-archive-shutdown","title":"Anna","updated":"2026-12-18","narrative":"正文","items":["c1demo0003",{"id":"c1demo0001"}]}]}"#,
    )
    .unwrap();
    assert_eq!(linked[0].items, vec!["c1demo0003", "c1demo0001"]);
}

#[test]
fn fulltext_aliases_become_two_reader_tabs() {
    let tabs = parse_tabs(r#"{"摘要":"中文要点","原文":"Original","译文":"译文"}"#).unwrap();
    assert_eq!(tabs[0].0, "sum");
    assert!(tabs[0].1.contains("中文要点"));
    assert_eq!(tabs[1].0, "full");
    assert!(tabs[1].1.contains("Original"));
    assert!(tabs[1].1.contains("译文"));
}

#[test]
fn real_sum_full_web_tabs_are_kept_apart() {
    let tabs = parse_tabs(
        r#"{"sum":{"html":"<p>摘要正文</p>","chars":4,"mins":1.0,"props":{}},"full":{"html":"<p>原文译文</p>","chars":4,"mins":1.0,"props":{}},"web":{"html":"<p>原网页正文</p>","chars":5,"mins":1.0,"props":{},"meta":{"site":"X"}}}"#,
    )
    .unwrap();
    assert_eq!(tabs.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), vec!["sum", "full", "web"]);
    assert!(tabs[0].1.contains("摘要正文"));
    assert!(tabs[1].1.contains("原文译文"));
    assert!(tabs[2].1.contains("原网页正文"));
}

#[test]
fn map_keyed_topics_use_object_keys_as_ids() {
    let topics = parse_topics_doc(
        r#"{"topics":{"annas-archive-shutdown":{"title":"Anna","updated":"2026-12-18","narrative":"正文"}}}"#,
    )
    .unwrap();
    assert_eq!(topics.len(), 1);
    assert_eq!(topics[0].id, "annas-archive-shutdown");
    assert_eq!(topics[0].title, "Anna");
}

#[test]
fn search_index_and_me_payload() {
    let map = parse_search(r#"{"v":1,"items":{"ab32ee925d":"国际象棋 评估条"}}"#).unwrap();
    assert_eq!(map.get("ab32ee925d").unwrap(), "国际象棋 评估条");
    let account = account_from_me(
        r#"{"user":{"username":"reader","role":"member","status":"active"},"via":"session","authMode":"dual"}"#,
    )
    .unwrap()
    .unwrap();
    assert_eq!(account.username, "reader");
    assert!(account_from_me(r#"{"user":null,"via":null}"#).unwrap().is_none());
}

#[test]
fn read_and_todo_oracles_follow_server_handlers() {
    let mut reads = HashMap::new();
    reads.insert(
        "ab32ee925d".into(),
        ReadRec {
            read: true,
            at: 200,
            how: "manual".into(),
            dirty: false,
        },
    );
    let errors = apply_read_ops(
        &mut reads,
        &[
            ReadOp {
                id: "ab32ee925d".into(),
                read: false,
                at: 200,
                how: "auto".into(),
            },
            ReadOp {
                id: "a8b2f6f851".into(),
                read: true,
                at: 300,
                how: "watched".into(),
            },
        ],
        1_000,
    );
    assert_eq!(errors, 0);
    assert!(reads["ab32ee925d"].read, "equal timestamp keeps the server record");
    assert!(reads["a8b2f6f851"].read);

    let mut todos = HashMap::new();
    let draft = TodoDraft {
        id: "ab32ee925d".into(),
        title: "棋".into(),
        category: "动态".into(),
        date: "2026-11-26".into(),
        url: "https://example.test/a".into(),
        note: String::new(),
        kind: "post".into(),
        feed_id: "ab32ee925d".into(),
        source: "site".into(),
        canvas_status: String::new(),
    };
    assert!(apply_todo_op(&mut todos, &TodoOp::Add { item: draft.clone() }, 10).is_none());
    assert!(apply_todo_op(&mut todos, &TodoOp::Remove { id: "ab32ee925d".into() }, 11).is_none());
    assert!(todos["ab32ee925d"].deleted);
    assert!(apply_todo_op(
        &mut todos,
        &TodoOp::Import { item: draft.clone() },
        12
    )
    .is_none());
    assert!(todos["ab32ee925d"].deleted, "import must not revive a tombstone");
    assert!(apply_todo_op(&mut todos, &TodoOp::Add { item: draft }, 13).is_none());
    assert!(!todos["ab32ee925d"].deleted, "add revives a removed item");
}
