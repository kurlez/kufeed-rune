use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct CommentPick {
    pub author: String,
    pub name: String,
    pub text: String,
    pub zh: String,
    pub likes: i64,
    pub kind: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct FeaturedComments {
    pub gist: String,
    pub kind: String,
    pub fetched_at: String,
    pub picks: Vec<CommentPick>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReaderDoc {
    pub html: String,
    pub chars: i64,
    pub mins: f64,
    pub props: Value,
    pub meta: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub date: String,
    pub title: String,
    pub author: String,
    pub source: String,
    pub category: String,
    pub takeaway: String,
    pub url: String,
    pub wiki_url: String,
    pub image: String,
    pub image_kind: String,
    pub image_source: String,
    pub poster: String,
    pub kind: String,
    pub scope: String,
    pub access: String,
    pub restricted: bool,
    pub themes: Vec<String>,
    pub tags: Vec<String>,
    pub topic_ids: Vec<String>,
    pub raw: String,
    pub read_tabs: Vec<String>,
    pub deep_dive: bool,
    pub rt: i64,
    pub comments: Option<FeaturedComments>,
    pub hn: String,
    pub hn_points: i64,
    pub hn_comments: i64,
    pub new_part: String,
    pub thumb: String,
    pub raw_url: String,
    pub weread: String,
    pub mp: String,
    pub play_id: String,
}

impl Default for Item {
    fn default() -> Self {
        Self {
            id: String::new(),
            date: String::new(),
            title: String::new(),
            author: String::new(),
            source: String::new(),
            category: String::new(),
            takeaway: String::new(),
            url: String::new(),
            wiki_url: String::new(),
            image: String::new(),
            image_kind: String::new(),
            image_source: String::new(),
            poster: String::new(),
            kind: String::new(),
            scope: String::new(),
            access: String::new(),
            restricted: false,
            themes: Vec::new(),
            tags: Vec::new(),
            topic_ids: Vec::new(),
            raw: "{}".into(),
            read_tabs: Vec::new(),
            deep_dive: false,
            rt: 0,
            comments: None,
            hn: String::new(),
            hn_points: 0,
            hn_comments: 0,
            new_part: String::new(),
            thumb: String::new(),
            raw_url: String::new(),
            weread: String::new(),
            mp: String::new(),
            play_id: String::new(),
        }
    }
}

impl Item {
    pub fn search_blob(&self) -> String {
        format!(
            "{} {} {} {} {} {} {} {}",
            self.title,
            self.author,
            self.source,
            self.category,
            self.takeaway,
            self.themes.join(" "),
            self.tags.join(" "),
            self.topic_ids.join(" ")
        )
        .to_lowercase()
    }

    pub fn search_blob_with_label(&self, source_label: &str) -> String {
        format!("{} {}", self.search_blob(), source_label).to_lowercase()
    }

    pub fn media_path(&self) -> Option<&str> {
        if !self.thumb.is_empty() {
            Some(self.thumb.as_str())
        } else if !self.poster.is_empty() {
            Some(self.poster.as_str())
        } else if !self.image.is_empty() {
            Some(self.image.as_str())
        } else {
            None
        }
    }

    pub fn has_reader(&self) -> bool {
        !self.read_tabs.is_empty()
    }

    pub fn comment_count(&self) -> usize {
        self.comments.as_ref().map(|c| c.picks.len()).unwrap_or(0)
    }

    fn raw_value(&self) -> Value {
        serde_json::from_str(&self.raw).unwrap_or(Value::Null)
    }

    pub fn duration_label(&self) -> String {
        str_field(&self.raw_value(), &["duration"])
    }

    pub fn duration_seconds(&self) -> i64 {
        parse_duration_seconds(&self.duration_label())
    }

    pub fn shelf_status(&self) -> String {
        str_field(&self.raw_value(), &["shelfStatus", "shelf_status", "status"])
    }

    pub fn book_progress(&self) -> Option<i64> {
        let v = self.raw_value();
        v.get("progress")
            .and_then(Value::as_i64)
            .or_else(|| v.get("progress").and_then(Value::as_f64).map(|n| n.round() as i64))
    }

    pub fn platform(&self) -> String {
        str_field(&self.raw_value(), &["platform"])
    }

    pub fn series_total(&self) -> i64 {
        self.raw_value()
            .get("total")
            .and_then(Value::as_i64)
            .unwrap_or(0)
    }

    pub fn episodes(&self) -> Vec<(i64, String, String)> {
        let mut out = Vec::new();
        if let Some(Value::Array(rows)) = self.raw_value().get("episodes") {
            for row in rows {
                out.push((
                    row.get("n").and_then(Value::as_i64).unwrap_or(0),
                    str_field(row, &["url"]),
                    str_field(row, &["part", "label"]),
                ));
            }
        }
        out
    }
}

pub fn parse_duration_seconds(label: &str) -> i64 {
    let parts: Vec<i64> = label
        .split(':')
        .filter_map(|p| p.trim().parse().ok())
        .collect();
    match parts.as_slice() {
        [h, m, s] => h * 3600 + m * 60 + s,
        [m, s] => m * 60 + s,
        [s] => *s,
        _ => 0,
    }
}

pub fn progress_payload(vid: &str, t: i64, d: i64) -> serde_json::Value {
    serde_json::json!({ "vid": vid, "t": t.max(0), "d": d.max(0) })
}

pub fn is_play_progress_id(id: &str, play_ids: &[String]) -> bool {
    valid_progress_id(id) && play_ids.iter().any(|p| p == id)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Topic {
    pub id: String,
    pub title: String,
    pub updated: String,
    pub narrative: String,
    pub items: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub key: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedFeed {
    pub updated: String,
    pub sources: Vec<Source>,
    pub topics: Vec<Topic>,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub username: String,
    pub role: String,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadRec {
    pub read: bool,
    pub at: i64,
    pub how: String,
    pub dirty: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadOp {
    pub id: String,
    pub read: bool,
    pub at: i64,
    pub how: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProgressRec {
    pub t: i64,
    pub d: i64,
    pub updated_at: i64,
    pub dirty: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TodoItem {
    pub id: String,
    pub title: String,
    pub category: String,
    pub date: String,
    pub url: String,
    pub note: String,
    pub kind: String,
    pub feed_id: String,
    pub source: String,
    pub status: String,
    pub deleted: bool,
    pub added_at: i64,
    pub updated_at: i64,
    pub dirty: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TodoDraft {
    pub id: String,
    pub title: String,
    pub category: String,
    pub date: String,
    pub url: String,
    pub note: String,
    pub kind: String,
    pub feed_id: String,
    pub source: String,
    pub canvas_status: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TodoOp {
    Add { item: TodoDraft },
    Import { item: TodoDraft },
    Status { id: String, status: String },
    Remove { id: String },
    Restore { id: String },
    Exported { id: String },
}

pub fn valid_read_id(id: &str) -> bool {
    let n = id.len();
    (4..=40).contains(&n)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn valid_progress_id(id: &str) -> bool {
    let n = id.len();
    (1..=40).contains(&n)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn normalize_how(how: &str) -> String {
    match how {
        "auto" | "manual" | "watched" => how.to_string(),
        _ => "manual".to_string(),
    }
}

fn str_field(v: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(Value::as_str) {
            return s.to_string();
        }
    }
    String::new()
}

fn bool_field(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn string_list(v: &Value, key: &str) -> Vec<String> {
    match v.get(key) {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect(),
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

pub fn parse_item(v: &Value) -> Option<Item> {
    parse_stored_item(v, None)
}

pub(crate) fn parse_stored_item(v: &Value, raw: Option<&str>) -> Option<Item> {
    let id = str_field(v, &["id"]);
    if id.is_empty() {
        return None;
    }
    let mut topic_ids = string_list(v, "topics");
    let one = str_field(v, &["topic", "topicId", "topic_id"]);
    if !one.is_empty() && !topic_ids.iter().any(|t| t == &one) {
        topic_ids.push(one);
    }
    Some(Item {
        id,
        date: str_field(v, &["date"]),
        title: str_field(v, &["title"]),
        author: str_field(v, &["author"]),
        source: str_field(v, &["source"]),
        category: str_field(v, &["category"]),
        takeaway: str_field(v, &["takeaway", "summary"]),
        url: str_field(v, &["url"]),
        wiki_url: str_field(v, &["wikiUrl", "wiki_url"]),
        image: str_field(v, &["image"]),
        image_kind: str_field(v, &["imageKind", "image_kind"]),
        image_source: str_field(v, &["imageSource", "image_source"]),
        poster: str_field(v, &["poster"]),
        kind: str_field(v, &["type"]),
        scope: str_field(v, &["scope"]),
        access: str_field(v, &["access"]),
        restricted: bool_field(v, "restricted"),
        themes: string_list(v, "themes"),
        tags: string_list(v, "tags"),
        topic_ids,
        raw: raw.map(str::to_owned).unwrap_or_else(|| v.to_string()),
        read_tabs: string_list(v, "read"),
        deep_dive: v.get("dd").is_some_and(|d| d.as_u64().unwrap_or(0) > 0 || d == true),
        rt: v.get("rt").and_then(Value::as_i64).unwrap_or(0),
        comments: parse_comments(v.get("comments")),
        hn: str_field(v, &["hn"]),
        hn_points: v.get("hnPoints").and_then(Value::as_i64).unwrap_or(0),
        hn_comments: v.get("hnComments").and_then(Value::as_i64).unwrap_or(0),
        new_part: str_field(v, &["newPart", "new_part"]),
        thumb: str_field(v, &["thumb"]),
        raw_url: str_field(v, &["rawUrl", "raw_url"]),
        weread: str_field(v, &["weread"]),
        mp: str_field(v, &["mp"]),
        play_id: v.get("play").and_then(|p| p.get("id")).and_then(Value::as_str).unwrap_or("").to_string(),
    })
}

fn parse_comments(v: Option<&Value>) -> Option<FeaturedComments> {
    let v = v?;
    if !v.is_object() {
        return None;
    }
    let mut picks = Vec::new();
    if let Some(Value::Array(a)) = v.get("picks") {
        for p in a {
            picks.push(CommentPick {
                author: str_field(p, &["author", "name"]),
                name: str_field(p, &["name", "author"]),
                text: str_field(p, &["text"]),
                zh: str_field(p, &["zh"]),
                likes: p.get("likes").and_then(Value::as_i64).unwrap_or(0),
                kind: str_field(p, &["kind"]),
                url: str_field(p, &["url"]),
            });
        }
    }
    Some(FeaturedComments {
        gist: str_field(v, &["gist"]),
        kind: str_field(v, &["kind"]),
        fetched_at: str_field(v, &["fetchedAt", "fetched_at"]),
        picks,
    })
}

fn id_list(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a
            .iter()
            .filter_map(|x| match x {
                Value::String(s) if !s.is_empty() => Some(s.clone()),
                Value::Object(_) => {
                    let id = str_field(x, &["id", "itemId", "item_id"]);
                    if id.is_empty() {
                        None
                    } else {
                        Some(id)
                    }
                }
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

pub fn parse_topic(v: &Value) -> Option<Topic> {
    parse_topic_with_id(v, "")
}

pub fn parse_topic_with_id(v: &Value, fallback_id: &str) -> Option<Topic> {
    let mut id = str_field(v, &["id"]);
    if id.is_empty() {
        id = fallback_id.to_string();
    }
    if id.is_empty() {
        return None;
    }
    let mut items = id_list(v.get("items").unwrap_or(&Value::Null));
    if items.is_empty() {
        items = id_list(v.get("articleIds").unwrap_or(&Value::Null));
    }
    if items.is_empty() {
        items = id_list(v.get("timeline").unwrap_or(&Value::Null));
    }
    Some(Topic {
        id,
        title: str_field(v, &["title"]),
        updated: str_field(v, &["updated", "date"]),
        narrative: str_field(v, &["narrative", "summary", "body"]),
        items,
    })
}

fn parse_topics_value(v: &Value) -> Vec<Topic> {
    match v {
        Value::Array(a) => a.iter().filter_map(parse_topic).collect(),
        Value::Object(m) => m
            .iter()
            .filter_map(|(k, v)| parse_topic_with_id(v, k))
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_sources_value(v: &Value, items: &[Item]) -> Vec<Source> {
    let mut out = Vec::new();
    match v {
        Value::Array(a) => {
            for x in a {
                let key = str_field(x, &["k", "key", "id", "source"]);
                let label = str_field(x, &["label", "name", "title"]);
                let key = if key.is_empty() { label.clone() } else { key };
                if key.is_empty() {
                    continue;
                }
                let label = if label.is_empty() { key.clone() } else { label };
                out.push(Source { key, label });
            }
        }
        Value::Object(m) => {
            for (k, x) in m {
                let label = if x.is_object() {
                    let l = str_field(x, &["label", "name", "title"]);
                    if l.is_empty() {
                        k.clone()
                    } else {
                        l
                    }
                } else {
                    k.clone()
                };
                out.push(Source {
                    key: k.clone(),
                    label,
                });
            }
        }
        _ => {}
    }
    if out.is_empty() {
        let mut seen = Vec::new();
        for it in items {
            if !it.source.is_empty() && !seen.iter().any(|s| s == &it.source) {
                seen.push(it.source.clone());
                out.push(Source {
                    key: it.source.clone(),
                    label: it.source.clone(),
                });
            }
        }
    }
    out.sort_by(|a, b| a.label.cmp(&b.label));
    out
}

pub fn parse_feed(text: &str) -> Result<ParsedFeed, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    parse_feed_value(&v)
}

pub fn parse_feed_value(v: &Value) -> Result<ParsedFeed, String> {
    if let Value::Array(a) = v {
        let items: Vec<Item> = a.iter().filter_map(parse_item).collect();
        let sources = parse_sources_value(&Value::Null, &items);
        return Ok(ParsedFeed {
            updated: String::new(),
            sources,
            topics: Vec::new(),
            items,
        });
    }
    let obj = v.as_object().ok_or_else(|| "信息流不是对象".to_string())?;
    let items = match obj.get("items") {
        Some(Value::Array(a)) => a.iter().filter_map(parse_item).collect::<Vec<_>>(),
        Some(Value::Object(m)) => m.values().filter_map(parse_item).collect(),
        _ => Vec::new(),
    };
    let mut topics = parse_topics_value(obj.get("topics").unwrap_or(&Value::Null));
    attach_topic_members(&mut topics, &items);
    let sources = parse_sources_value(obj.get("sources").unwrap_or(&Value::Null), &items);
    let updated = obj
        .get("updated")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok(ParsedFeed {
        updated,
        sources,
        topics,
        items,
    })
}

pub fn parse_topics_doc(text: &str) -> Result<Vec<Topic>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if let Some(t) = v.get("topics") {
        return Ok(parse_topics_value(t));
    }
    Ok(parse_topics_value(&v))
}

pub fn parse_search(text: &str) -> Result<std::collections::HashMap<String, String>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut out = std::collections::HashMap::new();
    if let Some(Value::Object(m)) = v.get("items") {
        for (k, val) in m {
            if let Some(s) = val.as_str() {
                out.insert(k.clone(), s.to_string());
            }
        }
    }
    Ok(out)
}

fn content_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Object(m) => {
            for k in ["markdown", "md", "text", "body", "content", "html"] {
                if let Some(Value::String(s)) = m.get(k) {
                    return Some(s.clone());
                }
            }
            None
        }
        _ => None,
    }
}

pub fn tab_label(key: &str) -> &'static str {
    match canon_tab(key).as_str() {
        "sum" => "中文摘要",
        "full" => "原文·译文",
        "web" => "原网页",
        _ => "正文",
    }
}

pub fn canon_tab(key: &str) -> String {
    let k = key.trim();
    let lower = k.to_lowercase();
    if k == "sum" || k.contains("摘要") || lower == "summary" || lower == "zh" || lower == "cn" || lower == "takeaway" {
        "sum".into()
    } else if k == "full" || k.contains("原文") || k.contains("译文") || lower == "original" || lower == "translation" || lower == "src" || lower == "en" {
        "full".into()
    } else if k == "web" || k.contains("网页") {
        "web".into()
    } else {
        k.to_string()
    }
}

pub fn parse_reader_doc(v: &Value) -> Option<ReaderDoc> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(ReaderDoc {
            html: s.clone(),
            chars: s.chars().count() as i64,
            mins: 0.0,
            props: Value::Object(Default::default()),
            meta: None,
        }),
        Value::Object(_) => {
            let html = content_text(v)?;
            if html.trim().is_empty() {
                return None;
            }
            Some(ReaderDoc {
                html,
                chars: v.get("chars").and_then(Value::as_i64).unwrap_or(0),
                mins: v.get("mins").and_then(Value::as_f64).unwrap_or(0.0),
                props: v.get("props").cloned().unwrap_or(Value::Object(Default::default())),
                meta: v.get("meta").cloned(),
            })
        }
        _ => None,
    }
}

pub fn doc_html(doc: &ReaderDoc) -> String {
    doc.html.clone()
}

fn alias_tab(key: &str) -> Option<&'static str> {
    match canon_tab(key).as_str() {
        "sum" => Some("sum"),
        "full" => Some("full"),
        "web" => Some("web"),
        _ => None,
    }
}

/// Parse reader tabs from gated `{full, web}`, pub item `{sum, tabs}`, or legacy aliases.
pub fn parse_tabs(text: &str) -> Result<Vec<(String, String)>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(tabs_from_value(&v))
}

pub fn tabs_from_value(v: &Value) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = Vec::new();
    let mut extra_full = Vec::new();
    if let Value::Object(m) = v {
        if looks_like_pub_object(m) {
            return Vec::new();
        }
        for (k, val) in m {
            if matches!(
                k.as_str(),
                "v" | "imgs" | "items" | "error" | "tabs" | "rt" | "g" | "webFail"
            ) {
                continue;
            }
            let Some(doc) = parse_reader_doc(val) else { continue };
            match alias_tab(k) {
                Some("sum") => upsert_tab(&mut found, "sum", doc.html),
                Some("web") => upsert_tab(&mut found, "web", doc.html),
                Some("full") => {
                    if k.contains("原文") && !k.contains("译文") {
                        extra_full.push(format!("## 原文\n\n{}", doc.html));
                    } else if k.contains("译文") && !k.contains("原文") {
                        extra_full.push(format!("## 译文\n\n{}", doc.html));
                    } else {
                        upsert_tab(&mut found, "full", doc.html);
                    }
                }
                _ => {}
            }
        }
    }
    if !found.iter().any(|(k, _)| k == "full") && !extra_full.is_empty() {
        found.push(("full".into(), extra_full.join("\n\n")));
    }
    let order = ["sum", "full", "web"];
    let mut out = Vec::new();
    for key in order {
        if let Some((_, body)) = found.iter().find(|(k, _)| k == key) {
            out.push((key.to_string(), body.clone()));
        }
    }
    out
}

fn looks_like_pub_object(m: &serde_json::Map<String, Value>) -> bool {
    m.contains_key("items") && m.contains_key("imgs")
}

fn upsert_tab(found: &mut Vec<(String, String)>, key: &str, body: String) {
    if let Some(slot) = found.iter_mut().find(|(k, _)| k == key) {
        slot.1 = body;
    } else {
        found.push((key.to_string(), body));
    }
}

pub fn attach_topic_members(topics: &mut [Topic], items: &[Item]) {
    for topic in topics {
        if !topic.items.is_empty() {
            continue;
        }
        let mut members: Vec<&Item> = items
            .iter()
            .filter(|it| it.topic_ids.iter().any(|t| t == &topic.id))
            .collect();
        members.sort_by(|a, b| a.date.cmp(&b.date).then(a.id.cmp(&b.id)));
        topic.items = members.into_iter().map(|it| it.id.clone()).collect();
    }
}

pub fn parse_read_map(text: &str) -> Result<std::collections::HashMap<String, ReadRec>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(read_map_from_value(&v))
}

pub fn read_map_from_value(v: &Value) -> std::collections::HashMap<String, ReadRec> {
    let mut out = std::collections::HashMap::new();
    let items = v.get("items").unwrap_or(v);
    if let Value::Object(m) = items {
        for (id, rec) in m {
            let read = rec.get("read").and_then(Value::as_bool).unwrap_or(false);
            let at = rec.get("at").and_then(Value::as_i64).unwrap_or(0);
            let how = normalize_how(rec.get("how").and_then(Value::as_str).unwrap_or("manual"));
            out.insert(
                id.clone(),
                ReadRec {
                    read,
                    at,
                    how,
                    dirty: false,
                },
            );
        }
    }
    out
}

pub fn parse_progress_map(text: &str) -> Result<std::collections::HashMap<String, ProgressRec>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut out = std::collections::HashMap::new();
    let items = v.get("items").unwrap_or(&v);
    if let Value::Object(m) = items {
        for (id, rec) in m {
            out.insert(
                id.clone(),
                ProgressRec {
                    t: rec.get("t").and_then(Value::as_i64).unwrap_or(0),
                    d: rec.get("d").and_then(Value::as_i64).unwrap_or(0),
                    updated_at: rec.get("updatedAt").and_then(Value::as_i64).unwrap_or(0),
                    dirty: false,
                },
            );
        }
    }
    Ok(out)
}

pub fn parse_todo_list(text: &str) -> Result<Vec<TodoItem>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(todo_list_from_value(&v))
}

pub fn todo_list_from_value(v: &Value) -> Vec<TodoItem> {
    let items = v.get("items").unwrap_or(v);
    let mut out = Vec::new();
    if let Value::Array(a) = items {
        for rec in a {
            if let Some(it) = todo_from_value(rec) {
                out.push(it);
            }
        }
    } else if let Value::Object(m) = items {
        for rec in m.values() {
            if let Some(it) = todo_from_value(rec) {
                out.push(it);
            }
        }
    }
    out
}

fn todo_from_value(rec: &Value) -> Option<TodoItem> {
    let id = str_field(rec, &["id"]);
    if id.is_empty() {
        return None;
    }
    Some(TodoItem {
        id,
        title: str_field(rec, &["title"]),
        category: str_field(rec, &["category"]),
        date: str_field(rec, &["date"]),
        url: str_field(rec, &["url"]),
        note: str_field(rec, &["note"]),
        kind: str_field(rec, &["type"]),
        feed_id: str_field(rec, &["feedId", "feed_id"]),
        source: str_field(rec, &["source"]),
        status: {
            let s = str_field(rec, &["status"]);
            if s == "done" {
                "done".into()
            } else {
                "todo".into()
            }
        },
        deleted: bool_field(rec, "deleted"),
        added_at: rec.get("addedAt").and_then(Value::as_i64).unwrap_or(0),
        updated_at: rec.get("updatedAt").and_then(Value::as_i64).unwrap_or(0),
        dirty: false,
    })
}

pub fn account_from_me(text: &str) -> Result<Option<Account>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    match v.get("user") {
        Some(Value::Object(_)) => {
            let u = v.get("user").unwrap();
            let username = str_field(u, &["username"]);
            if username.is_empty() {
                return Ok(None);
            }
            Ok(Some(Account {
                username,
                role: str_field(u, &["role"]),
                status: str_field(u, &["status"]),
            }))
        }
        _ => Ok(None),
    }
}

pub fn error_message(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text).ok()?;
    v.get("error")
        .and_then(Value::as_str)
        .map(|s| s.to_string())
}

fn slice_chars(s: &str, max: usize) -> String {
    s.trim().chars().take(max).collect()
}

pub fn clean_draft(raw: &TodoDraft) -> TodoDraft {
    let mut date = slice_chars(&raw.date, 10);
    if !date.is_empty() && !(date.len() == 10 && date.as_bytes()[4] == b'-' && date.as_bytes()[7] == b'-' && date.bytes().filter(|b| *b != b'-').all(|b| b.is_ascii_digit())) {
        date.clear();
    }
    let mut url = slice_chars(&raw.url, 2000);
    if !url.is_empty() && !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("HTTP://") || url.starts_with("HTTPS://")) {
        url.clear();
    }
    TodoDraft {
        id: raw.id.clone(),
        title: slice_chars(&raw.title, 300),
        category: slice_chars(&raw.category, 10),
        date,
        url,
        note: slice_chars(&raw.note, 2000),
        kind: slice_chars(&raw.kind, 10),
        feed_id: slice_chars(&raw.feed_id, 40),
        source: slice_chars(&raw.source, 10),
        canvas_status: slice_chars(&raw.canvas_status, 20),
    }
}

/// 与 `todo.js` 的 `apply` 相同：按顺序改内存中的清单，返回错误字符串或 `None`。
pub fn apply_todo_op(
    items: &mut std::collections::HashMap<String, TodoItem>,
    op: &TodoOp,
    now: i64,
) -> Option<String> {
    let id = match op {
        TodoOp::Add { item } | TodoOp::Import { item } => item.id.clone(),
        TodoOp::Status { id, .. }
        | TodoOp::Remove { id }
        | TodoOp::Restore { id }
        | TodoOp::Exported { id } => id.clone(),
    };
    if !valid_read_id(&id) {
        return Some("bad id".into());
    }
    match op {
        TodoOp::Add { item } | TodoOp::Import { item } => {
            let it = clean_draft(item);
            if it.title.is_empty() {
                return Some("missing title".into());
            }
            let cur = items.get(&id).cloned();
            let import = matches!(op, TodoOp::Import { .. });
            if import && cur.as_ref().map(|c| c.deleted).unwrap_or(false) {
                return None;
            }
            if import {
                if let Some(cur) = cur {
                    let mut next = cur;
                    if !it.title.is_empty() {
                        next.title = it.title;
                    }
                    if !it.category.is_empty() {
                        next.category = it.category;
                    }
                    if !it.date.is_empty() {
                        next.date = it.date;
                    }
                    if !it.url.is_empty() {
                        next.url = it.url;
                    }
                    if !it.note.is_empty() {
                        next.note = it.note;
                    }
                    if !it.kind.is_empty() {
                        next.kind = it.kind;
                    }
                    if !it.feed_id.is_empty() {
                        next.feed_id = it.feed_id;
                    }
                    next.updated_at = now;
                    items.insert(id, next);
                    return None;
                }
            }
            if cur.as_ref().map(|c| !c.deleted).unwrap_or(false) {
                return None;
            }
            let added_at = cur.as_ref().map(|c| c.added_at).unwrap_or(now);
            let status = if import && it.canvas_status == "已完成" {
                "done"
            } else {
                "todo"
            };
            let source = if import {
                "canvas".to_string()
            } else if it.source.is_empty() {
                "site".to_string()
            } else {
                it.source.clone()
            };
            items.insert(
                id.clone(),
                TodoItem {
                    id,
                    title: it.title,
                    category: it.category,
                    date: it.date,
                    url: it.url,
                    note: it.note,
                    kind: it.kind,
                    feed_id: it.feed_id,
                    source,
                    status: status.into(),
                    deleted: false,
                    added_at,
                    updated_at: now,
                    dirty: false,
                },
            );
            None
        }
        TodoOp::Status { status, .. } => {
            let Some(cur) = items.get_mut(&id) else {
                return Some("unknown id".into());
            };
            if status != "todo" && status != "done" {
                return Some("bad status".into());
            }
            cur.status = status.clone();
            cur.updated_at = now;
            None
        }
        TodoOp::Remove { .. } => {
            if let Some(cur) = items.get_mut(&id) {
                cur.deleted = true;
                cur.updated_at = now;
            }
            None
        }
        TodoOp::Restore { .. } => {
            if let Some(cur) = items.get_mut(&id) {
                cur.deleted = false;
                cur.updated_at = now;
            }
            None
        }
        TodoOp::Exported { .. } => {
            if let Some(cur) = items.get_mut(&id) {
                cur.updated_at = now;
            }
            None
        }
    }
}

/// 与 `read.js` 相同：`at` 更新者胜；相等时服务器已有记录保留。
pub fn apply_read_ops(
    items: &mut std::collections::HashMap<String, ReadRec>,
    ops: &[ReadOp],
    now: i64,
) -> usize {
    let mut errors = 0;
    for o in ops {
        let at = if o.at <= 0 { now } else { o.at.min(now + 60_000) };
        if !valid_read_id(&o.id) {
            errors += 1;
            continue;
        }
        if let Some(cur) = items.get(&o.id) {
            if cur.at >= at {
                continue;
            }
        }
        items.insert(
            o.id.clone(),
            ReadRec {
                read: o.read,
                at,
                how: normalize_how(&o.how),
                dirty: false,
            },
        );
    }
    errors
}

pub fn todo_op_json(op: &TodoOp) -> Value {
    match op {
        TodoOp::Add { item } | TodoOp::Import { item } => {
            let it = clean_draft(item);
            let mut obj = serde_json::Map::new();
            obj.insert("id".into(), Value::String(it.id));
            obj.insert("title".into(), Value::String(it.title));
            if !it.category.is_empty() {
                obj.insert("category".into(), Value::String(it.category));
            }
            if !it.date.is_empty() {
                obj.insert("date".into(), Value::String(it.date));
            }
            if !it.url.is_empty() {
                obj.insert("url".into(), Value::String(it.url));
            }
            if !it.note.is_empty() {
                obj.insert("note".into(), Value::String(it.note));
            }
            if !it.kind.is_empty() {
                obj.insert("type".into(), Value::String(it.kind));
            }
            if !it.feed_id.is_empty() {
                obj.insert("feedId".into(), Value::String(it.feed_id));
            }
            if !it.source.is_empty() {
                obj.insert("source".into(), Value::String(it.source));
            }
            serde_json::json!({
                "op": if matches!(op, TodoOp::Import { .. }) { "import" } else { "add" },
                "item": Value::Object(obj),
            })
        }
        TodoOp::Status { id, status } => serde_json::json!({"op":"status","id": id, "status": status}),
        TodoOp::Remove { id } => serde_json::json!({"op":"remove","id": id}),
        TodoOp::Restore { id } => serde_json::json!({"op":"restore","id": id}),
        TodoOp::Exported { id } => serde_json::json!({"op":"exported","id": id}),
    }
}

pub fn parse_todo_op(v: &Value) -> Option<TodoOp> {
    let op = v.get("op").and_then(Value::as_str)?;
    match op {
        "add" | "import" => {
            let item = v.get("item").unwrap_or(&Value::Null);
            let draft = TodoDraft {
                id: str_field(item, &["id"]).if_empty(str_field(v, &["id"])),
                title: str_field(item, &["title"]),
                category: str_field(item, &["category"]),
                date: str_field(item, &["date"]),
                url: str_field(item, &["url"]),
                note: str_field(item, &["note"]),
                kind: str_field(item, &["type"]),
                feed_id: str_field(item, &["feedId", "feed_id"]),
                source: str_field(item, &["source"]),
                canvas_status: str_field(item, &["canvasStatus"]),
            };
            if op == "import" {
                Some(TodoOp::Import { item: draft })
            } else {
                Some(TodoOp::Add { item: draft })
            }
        }
        "status" => Some(TodoOp::Status {
            id: str_field(v, &["id"]),
            status: str_field(v, &["status"]),
        }),
        "remove" => Some(TodoOp::Remove {
            id: str_field(v, &["id"]),
        }),
        "restore" => Some(TodoOp::Restore {
            id: str_field(v, &["id"]),
        }),
        "exported" => Some(TodoOp::Exported {
            id: str_field(v, &["id"]),
        }),
        _ => None,
    }
}

trait IfEmpty {
    fn if_empty(self, other: String) -> String;
}
impl IfEmpty for String {
    fn if_empty(self, other: String) -> String {
        if self.is_empty() {
            other
        } else {
            self
        }
    }
}
