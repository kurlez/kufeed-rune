use serde_json::{json, Value};

pub const PLATFORMS: &[&str] = &["小红书", "X", "Substack", "Letterboxd"];
pub const STYLES: &[&str] = &["纸面志", "默认杂志", "纯文字"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemSnapshot {
    pub id: String,
    pub title: String,
    pub source: String,
    pub url: String,
    pub date: String,
    pub topic: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Idea {
    pub id: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub item_ids: Vec<String>,
    pub item_snapshots: Vec<ItemSnapshot>,
    pub topic: String,
    pub angle: String,
    pub platforms: Vec<String>,
    pub style: String,
    pub label: String,
    pub r#ref: String,
    pub status: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DraftImage {
    pub url: String,
    pub alt: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Revision {
    pub at: i64,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Task {
    pub id: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub title: String,
    pub platform: String,
    pub style: String,
    pub angle: String,
    pub item_ids: Vec<String>,
    pub item_snapshots: Vec<ItemSnapshot>,
    pub idea_ids: Vec<String>,
    pub status: String,
    pub draft_summary: String,
    pub draft_path: String,
    pub draft_title: String,
    pub draft_body: String,
    pub draft_tags: Vec<String>,
    pub draft_images: Vec<DraftImage>,
    pub cover_thumb_url: String,
    pub published_url: String,
    pub published_at: i64,
    pub rating: Option<f64>,
    pub approved_at: Option<i64>,
    pub revisions: Vec<Revision>,
    pub webhook_dispatched_at: i64,
    pub webhook_status: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreatorState {
    pub ideas: Vec<Idea>,
    pub tasks: Vec<Task>,
    pub webhook_configured: bool,
}

pub fn item_ref(item_id: &str) -> String {
    if item_id.is_empty() {
        String::new()
    } else {
        format!("item:{item_id}")
    }
}

pub fn topic_ref(topic_id: &str) -> String {
    if topic_id.is_empty() {
        String::new()
    } else {
        format!("topic:{topic_id}")
    }
}

pub fn valid_letterboxd_rating(rating: f64) -> bool {
    if !(0.5..=5.0).contains(&rating) {
        return false;
    }
    let doubled = rating * 2.0;
    (doubled - doubled.round()).abs() < 1e-6
}

pub fn task_status_label(status: &str) -> &'static str {
    match status {
        "queued" => "排队中",
        "drafting" => "起草中",
        "review" => "待审阅",
        "revising" => "修改中",
        "publishing" => "发布中",
        "published" => "已发布",
        "canceled" => "已取消",
        _ => "未知",
    }
}

pub fn task_is_active(status: &str) -> bool {
    matches!(status, "queued" | "drafting" | "review" | "revising" | "publishing")
}

pub fn can_approve(status: &str) -> bool {
    matches!(status, "review" | "drafting")
}

fn str_field(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn i64_field(v: &Value, key: &str) -> i64 {
    let Some(x) = v.get(key) else { return 0 };
    if let Some(n) = x.as_i64() {
        return n;
    }
    if let Some(n) = x.as_f64() {
        return n as i64;
    }
    if let Some(s) = x.as_str() {
        if let Ok(n) = s.parse::<i64>() {
            return n;
        }
        if let Some(ms) = parse_iso_ms(s) {
            return ms;
        }
    }
    0
}

fn parse_iso_ms(s: &str) -> Option<i64> {
    // Backend timestamps are ISO-8601, e.g. 2026-12-20T01:25:15.123Z.
    let s = s.trim();
    if s.len() < 19 {
        return None;
    }
    let year: i32 = s.get(0..4)?.parse().ok()?;
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    let hour: u32 = s.get(11..13)?.parse().ok()?;
    let min: u32 = s.get(14..16)?.parse().ok()?;
    let sec: u32 = s.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    Some(((days * 86400) + hour as i64 * 3600 + min as i64 * 60 + sec as i64) * 1000)
}

fn days_from_civil(year: i32, month: u32, day: u32) -> Option<i64> {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era as i64 * 146097 + doe as i64 - 719468)
}

pub fn item_id_ok(id: &str) -> bool {
    let n = id.len();
    (4..=48).contains(&n) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn string_list(v: &Value, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_snapshot(v: &Value) -> ItemSnapshot {
    ItemSnapshot {
        id: str_field(v, "id"),
        title: str_field(v, "title"),
        source: str_field(v, "source"),
        url: str_field(v, "url"),
        date: str_field(v, "date"),
        topic: str_field(v, "topic"),
    }
}

fn parse_snapshots(v: &Value) -> Vec<ItemSnapshot> {
    v.get("itemSnapshots")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(parse_snapshot).collect())
        .unwrap_or_default()
}

pub fn parse_idea(v: &Value) -> Option<Idea> {
    let id = str_field(v, "id");
    if id.is_empty() {
        return None;
    }
    Some(Idea {
        id,
        created_at: i64_field(v, "createdAt"),
        updated_at: i64_field(v, "updatedAt"),
        item_ids: string_list(v, "itemIds"),
        item_snapshots: parse_snapshots(v),
        topic: str_field(v, "topic"),
        angle: str_field(v, "angle"),
        platforms: string_list(v, "platforms"),
        style: str_field(v, "style"),
        label: str_field(v, "label"),
        r#ref: str_field(v, "ref"),
        status: {
            let status = str_field(v, "status");
            if status.is_empty() { "pooled".into() } else { status }
        },
    })
}

pub fn parse_task(v: &Value) -> Option<Task> {
    let id = str_field(v, "id");
    if id.is_empty() {
        return None;
    }
    let images = v
        .get("draftImages")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|img| DraftImage {
                    url: str_field(img, "url"),
                    alt: str_field(img, "alt"),
                })
                .collect()
        })
        .unwrap_or_default();
    let revisions = v
        .get("revisions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|rev| Revision {
                    at: i64_field(rev, "at"),
                    text: str_field(rev, "text"),
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Task {
        id,
        created_at: i64_field(v, "createdAt"),
        updated_at: i64_field(v, "updatedAt"),
        title: str_field(v, "title"),
        platform: str_field(v, "platform"),
        style: str_field(v, "style"),
        angle: str_field(v, "angle"),
        item_ids: string_list(v, "itemIds"),
        item_snapshots: parse_snapshots(v),
        idea_ids: string_list(v, "ideaIds"),
        status: str_field(v, "status"),
        draft_summary: str_field(v, "draftSummary"),
        draft_path: str_field(v, "draftPath"),
        draft_title: str_field(v, "draftTitle"),
        draft_body: str_field(v, "draftBody"),
        draft_tags: string_list(v, "draftTags"),
        draft_images: images,
        cover_thumb_url: str_field(v, "coverThumbUrl"),
        published_url: str_field(v, "publishedUrl"),
        published_at: i64_field(v, "publishedAt"),
        rating: v.get("rating").and_then(Value::as_f64),
        approved_at: v.get("approvedAt").and_then(Value::as_i64),
        revisions,
        webhook_dispatched_at: i64_field(v, "webhookDispatchedAt"),
        webhook_status: str_field(v, "webhookStatus"),
    })
}

pub fn parse_creator_state(text: &str) -> Result<CreatorState, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    parse_creator_value(&v)
}

pub fn parse_creator_value(v: &Value) -> Result<CreatorState, String> {
    let ideas = v
        .get("ideas")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_idea).collect())
        .unwrap_or_default();
    let tasks = v
        .get("tasks")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_task).collect())
        .unwrap_or_default();
    Ok(CreatorState {
        ideas,
        tasks,
        webhook_configured: v.get("webhookConfigured").and_then(Value::as_bool).unwrap_or(false),
    })
}

pub fn snapshot_json(snap: &ItemSnapshot) -> Value {
    json!({
        "id": snap.id,
        "title": snap.title,
        "source": snap.source,
        "url": snap.url,
        "date": snap.date,
        "topic": snap.topic,
    })
}

pub fn save_idea_body(
    id: Option<&str>,
    item_ids: &[String],
    snapshots: &[ItemSnapshot],
    topic: &str,
    angle: &str,
    label: &str,
    r#ref: &str,
    platforms: &[String],
    style: &str,
) -> Value {
    let mut idea = json!({
        "itemIds": item_ids,
        "itemSnapshots": snapshots.iter().map(snapshot_json).collect::<Vec<_>>(),
        "topic": topic,
        "angle": angle,
        "label": label,
        "ref": r#ref,
        "platforms": platforms,
        "style": style,
    });
    if let Some(id) = id.filter(|id| !id.is_empty()) {
        idea["id"] = json!(id);
    }
    json!({ "action": "save_idea", "idea": idea })
}

pub fn create_task_body(
    title: &str,
    platform: &str,
    style: &str,
    angle: &str,
    item_ids: &[String],
    snapshots: &[ItemSnapshot],
    idea_ids: &[String],
) -> Value {
    json!({
        "action": "create_task",
        "title": title,
        "platform": platform,
        "style": style,
        "angle": angle,
        "itemIds": item_ids,
        "itemSnapshots": snapshots.iter().map(snapshot_json).collect::<Vec<_>>(),
        "ideaIds": idea_ids,
    })
}

pub fn demo_state() -> CreatorState {
    parse_creator_state(
        r#"{
          "webhookConfigured": true,
          "ideas": [{
            "id": "idea-demo",
            "createdAt": 1,
            "updatedAt": 1,
            "itemIds": ["demo-1"],
            "itemSnapshots": [{"id":"demo-1","title":"样例文章","source":"links","url":"https://example.test/a","date":"2026-12-18","topic":""}],
            "topic": "",
            "angle": "把这篇写成一条短评",
            "platforms": ["小红书"],
            "style": "纸面志",
            "label": "短评",
            "ref": "item:demo-1",
            "status": "pooled"
          }],
          "tasks": [{
            "id": "task-review",
            "createdAt": 1,
            "updatedAt": 2,
            "title": "样例待审",
            "platform": "Letterboxd",
            "style": "默认杂志",
            "angle": "从画面节奏写",
            "itemIds": ["demo-1"],
            "itemSnapshots": [{"id":"demo-1","title":"样例文章","source":"links","url":"https://example.test/a","date":"2026-12-18","topic":""}],
            "ideaIds": ["idea-demo"],
            "status": "review",
            "draftSummary": "草稿摘要",
            "draftPath": "",
            "draftTitle": "草稿标题",
            "draftBody": "草稿正文第一段。",
            "draftTags": ["影评"],
            "draftImages": [],
            "coverThumbUrl": "",
            "publishedUrl": "",
            "publishedAt": 0,
            "revisions": [],
            "webhookDispatchedAt": 1,
            "webhookStatus": "ok"
          },{
            "id": "task-pub",
            "createdAt": 1,
            "updatedAt": 3,
            "title": "已发布样例",
            "platform": "X",
            "style": "纯文字",
            "angle": "一句判断",
            "itemIds": [],
            "itemSnapshots": [],
            "ideaIds": [],
            "status": "published",
            "draftSummary": "",
            "draftPath": "",
            "draftTitle": "",
            "draftBody": "",
            "draftTags": [],
            "draftImages": [],
            "coverThumbUrl": "",
            "publishedUrl": "https://example.test/published",
            "publishedAt": 3,
            "revisions": [],
            "webhookDispatchedAt": 2,
            "webhookStatus": "ok"
          }]
        }"#,
    )
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_creator_payload_and_roundtrips_actions() {
        let state = demo_state();
        assert_eq!(state.ideas.len(), 1);
        assert_eq!(state.tasks.len(), 2);
        assert!(state.webhook_configured);
        assert_eq!(item_ref("abc"), "item:abc");
        assert_eq!(topic_ref("t1"), "topic:t1");
        assert!(valid_letterboxd_rating(0.5));
        assert!(valid_letterboxd_rating(4.5));
        assert!(!valid_letterboxd_rating(0.0));
        assert!(!valid_letterboxd_rating(4.2));
        assert!(can_approve("review"));
        assert!(can_approve("drafting"));
        assert!(!can_approve("queued"));
        let body = save_idea_body(
            None,
            &["demo-1".into()],
            &state.ideas[0].item_snapshots,
            "",
            "角度",
            "简称",
            "item:demo-1",
            &["X".into()],
            "纯文字",
        );
        assert_eq!(body["action"], "save_idea");
        assert!(body["idea"].get("id").is_none());
        let task = create_task_body("标题", "X", "纯文字", "角度", &[], &[], &["idea-demo".into()]);
        assert_eq!(task["platform"], "X");
        let iso = parse_creator_state(
            r#"{"ideas":[{"id":"idea1","createdAt":"2026-12-20T01:25:15.000Z","angle":"角度","status":"pooled"}],"tasks":[],"webhookConfigured":false}"#,
        )
        .unwrap();
        assert!(iso.ideas[0].created_at > 1_700_000_000_000);
        assert!(item_id_ok("e8facf02c1"));
        assert!(!item_id_ok("ab"));
    }

    #[test]
    fn creator_cache_roundtrip() {
        let home = std::env::temp_dir().join(format!("df-creator-{}", crate::paths::now_ms()));
        let _ = std::fs::remove_dir_all(&home);
        let db = crate::store::Db::open(&home).unwrap();
        let raw = serde_json::to_string(&serde_json::json!({
            "ideas": [],
            "tasks": [],
            "webhookConfigured": false
        })).unwrap();
        db.set_meta("creator_state", &raw).unwrap();
        let again = crate::store::Db::open(&home).unwrap();
        let cached = again.meta("creator_state").unwrap().unwrap();
        let state = parse_creator_state(&cached).unwrap();
        assert!(state.ideas.is_empty());
        let _ = std::fs::remove_dir_all(home);
    }
}
