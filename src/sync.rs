use std::collections::HashMap;

use crate::api::{looks_like_image, ApiError, Client};
use crate::model::{
    account_from_me, parse_feed, parse_progress_map, parse_read_map, parse_search, parse_tabs,
    parse_todo_list, parse_todo_op, Account, ProgressRec, ReadOp, ReadRec, TodoItem,
};
use crate::paths::{absolute_url, now_ms};
use crate::store::{read_op_from_payload, Db, OutboxRow};

pub const READ_BATCH: usize = 300;
pub const TODO_BATCH: usize = 300;

#[derive(Clone, Debug)]
pub struct SyncOutcome {
    pub online: bool,
    pub unauthorized: bool,
    pub account: Option<Account>,
    pub message: String,
    pub flushed: usize,
}

pub fn batches<T: Clone>(ops: &[T], size: usize) -> Vec<Vec<T>> {
    if ops.is_empty() || size == 0 {
        return Vec::new();
    }
    ops.chunks(size).map(|c| c.to_vec()).collect()
}

/// 与 `read.js` 相同：服务器已有记录的 `at` 大于或等于本地操作时，丢弃本地操作。
pub fn read_ops_to_send(server: &HashMap<String, ReadRec>, ops: &[ReadOp]) -> Vec<ReadOp> {
    ops.iter()
        .filter(|op| match server.get(&op.id) {
            Some(cur) => cur.at < op.at,
            None => true,
        })
        .cloned()
        .collect()
}

pub fn login(client: &mut Client, username: &str, password: &str) -> Result<Account, String> {
    let body = serde_json::json!({
        "username": username.trim(),
        "password": password,
        "device": "每日推荐桌面端",
    });
    let resp = client
        .call("POST", "/api/auth?op=login", Some(body.to_string().as_bytes()))
        .map_err(|e| e.to_string())?;
    if resp.status != 200 {
        return Err(crate::model::error_message(&resp.body).unwrap_or_else(|| "用户名或口令错误".into()));
    }
    if let Some(account) = account_from_me(&resp.body).map_err(|e| e.to_string())? {
        return Ok(account);
    }
    restore_session(client)?.ok_or_else(|| "登录后没有读到账号".into())
}

pub fn logout(client: &mut Client) {
    let _ = client.call("POST", "/api/auth?op=logout", Some(b"{}"));
    client.jar.clear();
}

pub fn restore_session(client: &mut Client) -> Result<Option<Account>, String> {
    match me(client) {
        Ok(Some(account)) => Ok(Some(account)),
        Ok(None) => refresh_then_me(client),
        Err(ApiError::Status { code: 401, .. }) => refresh_then_me(client),
        Err(e) => Err(e.to_string()),
    }
}

fn me(client: &mut Client) -> Result<Option<Account>, ApiError> {
    let resp = client.call("GET", "/api/auth?op=me", None)?;
    if resp.status == 401 {
        return Ok(None);
    }
    if resp.status >= 400 {
        return Err(ApiError::Status {
            code: resp.status,
            body: resp.body,
        });
    }
    account_from_me(&resp.body).map_err(ApiError::Decode)
}

fn refresh_then_me(client: &mut Client) -> Result<Option<Account>, String> {
    let resp = client
        .call("POST", "/api/auth?op=refresh", Some(b"{}"))
        .map_err(|e| e.to_string())?;
    if resp.status == 401 || resp.status == 403 {
        return Ok(None);
    }
    if resp.status >= 400 {
        return Err(format!("刷新会话失败（{}）", resp.status));
    }
    me(client).map_err(|e| e.to_string())
}

pub fn sync_all(
    client: &mut Client,
    db: &Db,
    precache_n: usize,
    image_max: u64,
    do_precache: bool,
) -> SyncOutcome {
    let account = match restore_session(client) {
        Ok(Some(account)) => account,
        Ok(None) => {
            return SyncOutcome {
                online: true,
                unauthorized: true,
                account: None,
                message: "需要重新登录".into(),
                flushed: 0,
            };
        }
        Err(err) => {
            return SyncOutcome {
                online: false,
                unauthorized: false,
                account: None,
                message: format!("离线：{err}"),
                flushed: 0,
            };
        }
    };

    if let Err(err) = pull_feed(client, db) {
        return SyncOutcome {
            online: false,
            unauthorized: false,
            account: Some(account),
            message: format!("同步失败，继续使用本地缓存：{err}"),
            flushed: 0,
        };
    }
    let _ = pull_search(client, db);
    let flushed = flush_outbox(client, db).unwrap_or(0);
    let _ = pull_state(client, db);
    if do_precache {
        let _ = precache(client, db, precache_n, image_max);
    } else {
        let _ = cache_posters(client, db, 12, image_max);
    }
    let _ = db.set_meta("last_sync", &now_ms().to_string());
    SyncOutcome {
        online: true,
        unauthorized: false,
        account: Some(account),
        message: "已同步".into(),
        flushed,
    }
}

fn pull_feed(client: &mut Client, db: &Db) -> Result<(), String> {
    let resp = client.get_json("/api/feed?f=items").map_err(|e| e.to_string())?;
    let feed = parse_feed(&resp.body)?;
    if feed.items.is_empty() && feed.updated.is_empty() && feed.topics.is_empty() {
        return Err("信息流是空的".into());
    }
    db.replace_feed(&feed).map_err(|e| e.to_string())
}

fn pull_search(client: &mut Client, db: &Db) -> Result<(), String> {
    let resp = client.call("GET", "/api/feed?f=search", None).map_err(|e| e.to_string())?;
    if resp.status >= 400 {
        return Ok(());
    }
    let map = parse_search(&resp.body)?;
    for (id, text) in map {
        let _ = db.put_document(&id, "检索", &text);
    }
    Ok(())
}

fn pull_state(client: &mut Client, db: &Db) -> Result<(), String> {
    if let Ok(resp) = client.call("GET", "/api/state?p=todo,read", None) {
        if resp.status < 400 {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&resp.body) {
                if let Some(parts) = v.get("parts") {
                    if let Some(read) = parts.get("read") {
                        reconcile_read(db, &crate::model::read_map_from_value(read))?;
                    }
                    if let Some(todo) = parts.get("todo") {
                        reconcile_todos(db, &crate::model::todo_list_from_value(todo))?;
                    }
                }
            }
        }
    } else {
        if let Ok(resp) = client.call("GET", "/api/read", None) {
            if resp.status < 400 {
                reconcile_read(db, &parse_read_map(&resp.body).unwrap_or_default())?;
            }
        }
        if let Ok(resp) = client.call("GET", "/api/todo", None) {
            if resp.status < 400 {
                reconcile_todos(db, &parse_todo_list(&resp.body).unwrap_or_default())?;
            }
        }
    }
    if let Ok(resp) = client.call("GET", "/api/progress", None) {
        if resp.status < 400 {
            reconcile_progress(db, &parse_progress_map(&resp.body).unwrap_or_default())?;
        }
    }
    Ok(())
}

fn reconcile_read(db: &Db, server: &HashMap<String, ReadRec>) -> Result<(), String> {
    let local = db.load_read().map_err(|e| e.to_string())?;
    let mut next = server.clone();
    for (id, rec) in &local {
        if rec.dirty {
            let server_at = server.get(id).map(|r| r.at).unwrap_or(i64::MIN);
            if rec.at > server_at {
                next.insert(id.clone(), rec.clone());
            }
        }
    }
    db.replace_read(&next).map_err(|e| e.to_string())
}

fn reconcile_todos(db: &Db, server: &[TodoItem]) -> Result<(), String> {
    let pending = db
        .outbox()
        .map_err(|e| e.to_string())?
        .into_iter()
        .any(|r| r.kind == "todo");
    if pending {
        return Ok(());
    }
    db.replace_todos(server).map_err(|e| e.to_string())
}

fn reconcile_progress(db: &Db, server: &HashMap<String, ProgressRec>) -> Result<(), String> {
    let local = db.load_progress().map_err(|e| e.to_string())?;
    for (id, rec) in server {
        let dirty = local.get(id).map(|r| r.dirty).unwrap_or(false);
        if !dirty {
            db.apply_progress_server(id, rec).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn flush_outbox(client: &mut Client, db: &Db) -> Result<usize, String> {
    let rows = db.outbox().map_err(|e| e.to_string())?;
    let mut flushed = 0;
    flushed += flush_reads(client, db, &rows)?;
    flushed += flush_progress(client, db, &rows)?;
    flushed += flush_todos(client, db, &rows)?;
    Ok(flushed)
}

fn flush_reads(client: &mut Client, db: &Db, rows: &[OutboxRow]) -> Result<usize, String> {
    let read_rows: Vec<&OutboxRow> = rows.iter().filter(|r| r.kind == "read").collect();
    if read_rows.is_empty() {
        return Ok(0);
    }
    let resp = client.call("GET", "/api/read", None).map_err(|e| e.to_string())?;
    if resp.status >= 400 {
        return Err(format!("读取已读状态失败（{}）", resp.status));
    }
    let server = parse_read_map(&resp.body).unwrap_or_default();
    let mut ops = Vec::new();
    let mut drop_seq = Vec::new();
    let mut send_seq = Vec::new();
    for row in &read_rows {
        let Some(op) = read_op_from_payload(&row.payload) else {
            drop_seq.push(row.seq);
            continue;
        };
        if read_ops_to_send(&server, std::slice::from_ref(&op)).is_empty() {
            drop_seq.push(row.seq);
        } else {
            ops.push(op);
            send_seq.push(row.seq);
        }
    }
    db.ack(&drop_seq).map_err(|e| e.to_string())?;
    if ops.is_empty() {
        reconcile_read(db, &server)?;
        return Ok(drop_seq.len());
    }
    let mut latest = server;
    for chunk in batches(&ops, READ_BATCH) {
        let body = serde_json::json!({ "ops": chunk.iter().map(|op| serde_json::json!({
            "id": op.id, "read": op.read, "at": op.at, "how": op.how
        })).collect::<Vec<_>>() });
        let resp = client
            .call("POST", "/api/read", Some(body.to_string().as_bytes()))
            .map_err(|e| e.to_string())?;
        if resp.status >= 400 {
            return Err(format!("提交已读失败（{}）", resp.status));
        }
        latest = parse_read_map(&resp.body).unwrap_or(latest);
    }
    db.ack(&send_seq).map_err(|e| e.to_string())?;
    reconcile_read(db, &latest)?;
    Ok(drop_seq.len() + send_seq.len())
}

fn flush_progress(client: &mut Client, db: &Db, rows: &[OutboxRow]) -> Result<usize, String> {
    let mut n = 0;
    for row in rows.iter().filter(|r| r.kind == "progress") {
        let resp = client
            .call("POST", "/api/progress", Some(row.payload.as_bytes()))
            .map_err(|e| e.to_string())?;
        if resp.status >= 400 {
            return Err(format!("提交阅读进度失败（{}）", resp.status));
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&resp.body) {
            if let Some(item) = v.get("item") {
                let rec = ProgressRec {
                    t: item.get("t").and_then(|x| x.as_i64()).unwrap_or(0),
                    d: item.get("d").and_then(|x| x.as_i64()).unwrap_or(0),
                    updated_at: item.get("updatedAt").and_then(|x| x.as_i64()).unwrap_or(now_ms()),
                    dirty: false,
                };
                db.apply_progress_server(&row.entity, &rec).map_err(|e| e.to_string())?;
            }
        }
        db.ack(&[row.seq]).map_err(|e| e.to_string())?;
        n += 1;
    }
    Ok(n)
}

fn flush_todos(client: &mut Client, db: &Db, rows: &[OutboxRow]) -> Result<usize, String> {
    let todo_rows: Vec<&OutboxRow> = rows.iter().filter(|r| r.kind == "todo").collect();
    if todo_rows.is_empty() {
        return Ok(0);
    }
    let mut ops = Vec::new();
    let mut seqs = Vec::new();
    for row in &todo_rows {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&row.payload) else {
            seqs.push(row.seq);
            continue;
        };
        if parse_todo_op(&v).is_some() {
            ops.push(v);
            seqs.push(row.seq);
        } else {
            seqs.push(row.seq);
        }
    }
    for chunk in batches(&ops, TODO_BATCH) {
        let body = serde_json::json!({ "ops": chunk });
        let resp = client
            .call("POST", "/api/todo", Some(body.to_string().as_bytes()))
            .map_err(|e| e.to_string())?;
        if resp.status >= 400 {
            return Err(format!("提交待办失败（{}）", resp.status));
        }
    }
    db.ack(&seqs).map_err(|e| e.to_string())?;
    if let Ok(resp) = client.call("GET", "/api/todo", None) {
        if resp.status < 400 {
            if let Ok(list) = parse_todo_list(&resp.body) {
                db.replace_todos(&list).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(seqs.len())
}

pub fn fetch_article(client: &mut Client, db: &Db, id: &str, image_max: u64) -> Result<(), String> {
    let path = format!("/api/fulltext?id={id}");
    let resp = client.call("GET", &path, None).map_err(|e| e.to_string())?;
    let mut tabs = if resp.status < 400 {
        parse_tabs(&resp.body).unwrap_or_default()
    } else {
        Vec::new()
    };
    if tabs.is_empty() {
        if let Ok(pub_resp) = client.call("GET", "/api/fulltext?f=pub", None) {
            if pub_resp.status < 400 {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&pub_resp.body) {
                    if let Some(item) = v.get("items").and_then(|m| m.get(id)) {
                        tabs = crate::model::tabs_from_value(item);
                    }
                }
            }
        }
    }
    if tabs.is_empty() {
        if let Ok(items) = db.load_items() {
            if let Some(item) = items.into_iter().find(|it| it.id == id) {
                if !item.takeaway.is_empty() {
                    tabs.push(("中文摘要".into(), item.takeaway.clone()));
                }
            }
        }
    }
    for (tab, body) in &tabs {
        db.put_document(id, tab, body).map_err(|e| e.to_string())?;
        cache_markdown_images(client, db, id, body, image_max);
    }
    Ok(())
}

fn cache_markdown_images(client: &mut Client, db: &Db, id: &str, body: &str, image_max: u64) {
    for src in markdown_image_srcs(body) {
        let url = if src.starts_with("http://") || src.starts_with("https://") {
            src.clone()
        } else if src.starts_with("img:") || (!src.contains('/') && !src.contains('.')) {
            format!("/api/fulltext?img={src}&id={id}")
        } else {
            src.clone()
        };
        let _ = fetch_image(client, db, &url, image_max);
    }
}

pub fn markdown_image_srcs(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.find("![") {
        rest = &rest[at + 2..];
        let Some(close) = rest.find("](") else { break };
        let after = &rest[close + 2..];
        let Some(end) = after.find(')') else { break };
        let src = after[..end].trim();
        if !src.is_empty() {
            out.push(src.to_string());
        }
        rest = &after[end + 1..];
    }
    out
}

pub fn fetch_image(client: &mut Client, db: &Db, path_or_url: &str, image_max: u64) -> Result<(), String> {
    let url = absolute_url(&client.base, path_or_url);
    let key = crate::paths::fnv_key(&url);
    if db.touch_image(&key).ok().flatten().is_some() {
        return Ok(());
    }
    let resp = client.call("GET", &url, None).map_err(|e| e.to_string())?;
    if resp.status >= 400 || !looks_like_image(&resp.bytes, &resp.content_type) {
        return Err("不是图片".into());
    }
    db.put_image(&url, &resp.bytes, image_max).map_err(|e| e.to_string())?;
    Ok(())
}

fn cache_posters(client: &mut Client, db: &Db, limit: usize, image_max: u64) -> Result<(), String> {
    let items = db.load_items().map_err(|e| e.to_string())?;
    for item in items.iter().take(limit) {
        if let Some(path) = item.media_path() {
            let _ = fetch_image(client, db, path, image_max);
        }
    }
    Ok(())
}

pub fn precache(client: &mut Client, db: &Db, n: usize, image_max: u64) -> Result<usize, String> {
    let items = db.load_items().map_err(|e| e.to_string())?;
    let todos = db.load_todos().unwrap_or_default();
    let mut ids: Vec<String> = items.iter().take(n).map(|it| it.id.clone()).collect();
    for todo in todos.iter().filter(|t| !t.deleted) {
        let id = if todo.feed_id.is_empty() { todo.id.clone() } else { todo.feed_id.clone() };
        if !ids.iter().any(|x| x == &id) {
            ids.push(id);
        }
    }
    let mut done = 0;
    for id in &ids {
        if fetch_article(client, db, id, image_max).is_ok() {
            done += 1;
        }
        if let Some(item) = items.iter().find(|it| &it.id == id) {
            if let Some(path) = item.media_path() {
                let _ = fetch_image(client, db, path, image_max);
            }
        }
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::mock::{spawn, HttpResp};
    use crate::api::CookieJar;
    use crate::model::{parse_feed, TodoDraft, TodoOp};
    use std::sync::{Arc, Mutex};

    fn tmp() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let p = std::env::temp_dir().join(format!(
            "df-sync-{}-{}-{}",
            std::process::id(),
            now_ms(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn read_conflict_matches_server_rule() {
        let mut server = HashMap::new();
        server.insert(
            "ab32ee925d".into(),
            ReadRec {
                read: true,
                at: 200,
                how: "manual".into(),
                dirty: false,
            },
        );
        let older = ReadOp {
            id: "ab32ee925d".into(),
            read: false,
            at: 150,
            how: "auto".into(),
        };
        let equal = ReadOp {
            id: "ab32ee925d".into(),
            read: false,
            at: 200,
            how: "manual".into(),
        };
        let newer = ReadOp {
            id: "ab32ee925d".into(),
            read: false,
            at: 250,
            how: "manual".into(),
        };
        assert!(read_ops_to_send(&server, &[older]).is_empty());
        assert!(read_ops_to_send(&server, &[equal]).is_empty(), "equal at keeps the server");
        assert_eq!(read_ops_to_send(&server, &[newer]).len(), 1);
    }

    #[test]
    fn batches_respect_server_limit() {
        let ops: Vec<u32> = (0..301).collect();
        let chunks = batches(&ops, READ_BATCH);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].len(), 300);
        assert_eq!(chunks[1].len(), 1);
        assert!(batches::<u32>(&[], READ_BATCH).is_empty());
    }

    #[test]
    fn flush_drops_stale_read_and_posts_newer_todo() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen2 = seen.clone();
        let server_read = Arc::new(Mutex::new(serde_json::json!({
            "items": { "ab32ee925d": { "read": true, "at": 500, "how": "manual" } }
        })));
        let server_read2 = server_read.clone();
        let server = spawn(move |req| {
            seen2.lock().unwrap().push(format!("{} {}", req.method, req.path));
            if req.path.starts_with("/api/auth?op=me") {
                return HttpResp::json(200, r#"{"user":{"username":"reader","role":"member","status":"active"},"via":"session"}"#);
            }
            if req.path.starts_with("/api/feed?f=items") {
                return HttpResp::json(200, include_str!("../fixtures/sample_items.json"));
            }
            if req.path.starts_with("/api/feed?f=search") {
                return HttpResp::json(200, r#"{"v":1,"items":{"ab32ee925d":"国际象棋 评估条"}}"#);
            }
            if req.path.starts_with("/api/read") && req.method == "GET" {
                return HttpResp::json(200, &server_read2.lock().unwrap().to_string());
            }
            if req.path.starts_with("/api/read") && req.method == "POST" {
                let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
                let ops = body["ops"].as_array().cloned().unwrap_or_default();
                assert!(ops.len() <= 300);
                let mut map = server_read2.lock().unwrap();
                for op in ops {
                    let id = op["id"].as_str().unwrap().to_string();
                    let at = op["at"].as_i64().unwrap();
                    let cur = map["items"].get(&id).and_then(|r| r.get("at")).and_then(|v| v.as_i64()).unwrap_or(0);
                    if cur >= at {
                        continue;
                    }
                    map["items"][&id] = serde_json::json!({"read": op["read"], "at": at, "how": op["how"]});
                }
                return HttpResp::json(200, &map.to_string());
            }
            if req.path.starts_with("/api/todo") && req.method == "POST" {
                return HttpResp::json(200, r#"{"ok":true,"errors":0,"items":[{"id":"ab32ee925d","title":"HumanFish","status":"todo","source":"site","feedId":"ab32ee925d"}]}"#);
            }
            if req.path.starts_with("/api/todo") && req.method == "GET" {
                return HttpResp::json(200, r#"{"items":[{"id":"ab32ee925d","title":"HumanFish","status":"todo","source":"site","feedId":"ab32ee925d"}],"updatedAt":1}"#);
            }
            if req.path.starts_with("/api/progress") && req.method == "GET" {
                return HttpResp::json(200, r#"{"items":{}}"#);
            }
            if req.path.starts_with("/api/progress") && req.method == "POST" {
                return HttpResp::json(200, r#"{"ok":true,"item":{"t":12,"d":400,"updatedAt":9}}"#);
            }
            if req.path.starts_with("/api/state") {
                return HttpResp::json(200, r#"{"parts":{"read":{"items":{"ab32ee925d":{"read":true,"at":500,"how":"manual"}}},"todo":{"items":[]}}}"#);
            }
            if req.path.starts_with("/api/fulltext") {
                return HttpResp::json(200, r#"{"摘要":"离线摘要","原文":"Original paragraph.","译文":"译文段落。"}"#);
            }
            HttpResp::json(404, r#"{"error":"not found"}"#)
        });

        let home = tmp();
        let db = Db::open(&home).unwrap();
        let feed = parse_feed(include_str!("../fixtures/sample_items.json")).unwrap();
        db.replace_feed(&feed).unwrap();
        db.set_read("ab32ee925d", false, 100, "manual").unwrap();
        db.set_read("a8b2f6f851", true, 800, "auto").unwrap();
        db.enqueue_todo(&TodoOp::Add {
            item: TodoDraft {
                id: "ab32ee925d".into(),
                title: "HumanFish".into(),
                category: "动态".into(),
                date: "2026-11-26".into(),
                url: "https://example.test/a".into(),
                note: String::new(),
                kind: "post".into(),
                feed_id: "ab32ee925d".into(),
                source: "site".into(),
                canvas_status: String::new(),
            },
        })
        .unwrap();
        db.set_progress("ab32ee925d", 12, 400).unwrap();

        let mut jar = CookieJar::default();
        jar.ingest("__Host-df_at=tok; Path=/; Secure", "127.0.0.1", false);
        let mut client = Client::new(server.url.clone(), jar).unwrap();
        let outcome = sync_all(&mut client, &db, 2, 500 * 1024 * 1024, true);
        assert!(outcome.online, "{}", outcome.message);
        assert!(!outcome.unauthorized);

        let read = db.load_read().unwrap();
        assert!(read["ab32ee925d"].read, "stale local unread must lose to server at=500");
        assert_eq!(read["ab32ee925d"].at, 500);
        assert!(read["a8b2f6f851"].read);
        assert_eq!(read["a8b2f6f851"].at, 800);
        assert!(db.outbox().unwrap().iter().all(|r| r.kind != "read" && r.kind != "todo" && r.kind != "progress"));
        let docs = db.load_documents().unwrap();
        assert!(docs.get(&("ab32ee925d".into(), "中文摘要".into())).unwrap().contains("离线摘要"));
        assert!(docs.get(&("ab32ee925d".into(), "原文·译文".into())).unwrap().contains("译文段落"));
        let hits = db.search_ids("国际象棋").unwrap();
        assert!(hits.iter().any(|id| id == "ab32ee925d"));
        let posted = seen.lock().unwrap().clone();
        assert!(posted.iter().any(|l| l.starts_with("POST /api/read")), "{posted:?}");
        assert!(posted.iter().any(|l| l.starts_with("POST /api/todo")));
        assert!(posted.iter().any(|l| l.starts_with("POST /api/progress")));
        let _ = std::fs::remove_dir_all(home);
    }
}
