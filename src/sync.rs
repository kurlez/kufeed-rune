use std::collections::HashMap;

use crate::api::{looks_like_image, ApiError, Client};
use crate::model::{
    account_from_me, parse_feed, parse_progress_map, parse_read_map, parse_search, parse_tabs,
    parse_todo_list, parse_todo_op, Account, ProgressRec, ReadOp, ReadRec, TodoItem,
};
use crate::paths::{absolute_url, now_ms};
use crate::store::{read_op_from_payload, Db, OutboxRow, SyncMeta};

#[derive(Clone, Debug, Default)]
pub struct SyncStats {
    pub added: usize,
    pub updated: usize,
    pub skipped: usize,
}

impl SyncStats {
    pub fn summary(&self) -> String {
        format!(
            "增量同步：新增 {} / 更新 {} / 跳过缓存 {}",
            self.added, self.updated, self.skipped
        )
    }
}

pub fn body_hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

fn prefetch_slot() -> &'static std::sync::Mutex<HashMap<String, crate::api::RawResp>> {
    static SLOT: std::sync::OnceLock<std::sync::Mutex<HashMap<String, crate::api::RawResp>>> =
        std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

fn conditional_get(
    client: &mut Client,
    db: &Db,
    endpoint: &str,
) -> Result<(crate::api::RawResp, bool), String> {
    let key = format!("{}{}", client.base, endpoint);
    if let Ok(mut slot) = prefetch_slot().lock() {
        if let Some(resp) = slot.remove(&key) {
            return finish_conditional(db, endpoint, resp);
        }
    }
    let prev = db.sync_meta(endpoint).ok().flatten().unwrap_or_default();
    let resp = client
        .call_conditional("GET", endpoint, None, &prev.etag, &prev.last_modified)
        .map_err(|e| e.to_string())?;
    finish_conditional(db, endpoint, resp)
}

fn finish_conditional(
    db: &Db,
    endpoint: &str,
    resp: crate::api::RawResp,
) -> Result<(crate::api::RawResp, bool), String> {
    let prev = db.sync_meta(endpoint).ok().flatten().unwrap_or_default();
    if resp.status == 304 {
        return Ok((resp, true));
    }
    if resp.status < 400 {
        let hash = body_hash(&resp.bytes);
        if !prev.body_hash.is_empty() && prev.body_hash == hash {
            let _ = db.set_sync_meta(
                endpoint,
                &SyncMeta {
                    etag: if resp.etag.is_empty() { prev.etag } else { resp.etag.clone() },
                    last_modified: if resp.last_modified.is_empty() {
                        prev.last_modified
                    } else {
                        resp.last_modified.clone()
                    },
                    body_hash: hash,
                },
            );
            return Ok((resp, true));
        }
    }
    Ok((resp, false))
}

fn remember_endpoint(db: &Db, endpoint: &str, resp: &crate::api::RawResp) {
    let _ = db.set_sync_meta(
        endpoint,
        &SyncMeta {
            etag: resp.etag.clone(),
            last_modified: resp.last_modified.clone(),
            body_hash: body_hash(&resp.bytes),
        },
    );
}

pub const READ_BATCH: usize = 300;
pub const TODO_BATCH: usize = 300;

#[derive(Clone, Debug)]
pub struct SyncOutcome {
    pub online: bool,
    pub unauthorized: bool,
    pub account: Option<Account>,
    pub message: String,
    pub flushed: usize,
    pub stats: SyncStats,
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
                stats: SyncStats::default(),
            };
        }
        Err(err) => {
            return SyncOutcome {
                online: false,
                unauthorized: false,
                account: None,
                message: format!("离线：{err}"),
                flushed: 0,
                stats: SyncStats::default(),
            };
        }
    };

    let mut stats = SyncStats::default();
    prefetch_metadata(client, db);
    if let Err(err) = pull_feed(client, db, &mut stats) {
        return SyncOutcome {
            online: false,
            unauthorized: false,
            account: Some(account),
            message: format!("同步失败，继续使用本地缓存：{err}"),
            flushed: 0,
            stats,
        };
    }
    let _ = pull_topics(client, db, &mut stats);
    let _ = pull_search(client, db, &mut stats);
    let _ = pull_people_stats(client, db, &mut stats);
    let _ = db.set_meta("role", &account.role);
    let _ = pull_pub_stats(client, db, &account.role, &mut stats);
    let flushed = flush_outbox(client, db).unwrap_or(0);
    let _ = pull_state(client, db);
    if is_admin(&account.role) {
        let _ = pull_creator(client, db);
    }
    if do_precache {
        let prefer = Vec::new();
        let _ = precache_reading_order(client, db, &prefer, precache_n, image_max, |_, _, _| {});
    } else {
        let _ = cache_posters(client, db, 12, image_max, &mut stats);
    }
    let _ = db.set_meta("last_sync", &now_ms().to_string());
    SyncOutcome {
        online: true,
        unauthorized: false,
        account: Some(account),
        message: stats.summary(),
        flushed,
        stats,
    }
}

fn prefetch_metadata(client: &Client, db: &Db) {
    let endpoints = [
        "/api/feed?f=items",
        "/topics.json",
        "/people.json",
        "/api/fulltext?f=pub",
        "/read/pub.json",
        "/api/progress",
    ];
    let mut jobs = Vec::new();
    for endpoint in endpoints {
        let prev = db.sync_meta(endpoint).ok().flatten().unwrap_or_default();
        jobs.push((endpoint.to_string(), prev.etag, prev.last_modified));
    }
    let base = client.base.clone();
    let jar = client.jar.clone();
    std::thread::scope(|scope| {
        for (endpoint, etag, last_modified) in jobs {
            let base = base.clone();
            let jar = jar.clone();
            scope.spawn(move || {
                if let Ok(mut worker) = Client::new(base.clone(), jar) {
                    if let Ok(resp) = worker.call_conditional("GET", &endpoint, None, &etag, &last_modified) {
                        if let Ok(mut slot) = prefetch_slot().lock() {
                            slot.insert(format!("{base}{endpoint}"), resp);
                        }
                    }
                }
            });
        }
    });
}

fn pull_feed(client: &mut Client, db: &Db, stats: &mut SyncStats) -> Result<(), String> {
    let endpoint = "/api/feed?f=items";
    let (resp, unchanged) = conditional_get(client, db, endpoint)?;
    if unchanged {
        stats.skipped += 1;
        return Ok(());
    }
    if resp.status == 401 || resp.status == 403 {
        return Err(format!("信息流返回 {}", resp.status));
    }
    if resp.status >= 400 {
        return Err(format!("信息流返回 {}", resp.status));
    }
    let feed = parse_feed(&resp.body)?;
    if feed.items.is_empty() && feed.updated.is_empty() && feed.topics.is_empty() {
        return Err("信息流是空的".into());
    }
    let delta = db.upsert_feed_incremental(&feed).map_err(|e| e.to_string())?;
    stats.added += delta.added;
    stats.updated += delta.updated;
    stats.skipped += delta.skipped;
    remember_endpoint(db, endpoint, &resp);
    Ok(())
}

fn pull_topics(client: &mut Client, db: &Db, stats: &mut SyncStats) -> Result<(), String> {
    let endpoint = "/topics.json";
    let (resp, unchanged) = conditional_get(client, db, endpoint)?;
    if unchanged {
        stats.skipped += 1;
        return Ok(());
    }
    if resp.status >= 400 {
        return Ok(());
    }
    let topics = crate::model::parse_topics_doc(&resp.body)?;
    if topics.is_empty() {
        return Ok(());
    }
    let feed = crate::model::ParsedFeed {
        updated: String::new(),
        sources: Vec::new(),
        topics,
        items: Vec::new(),
    };
    let delta = db.upsert_feed_incremental(&feed).map_err(|e| e.to_string())?;
    stats.added += delta.added;
    stats.updated += delta.updated;
    stats.skipped += delta.skipped;
    remember_endpoint(db, endpoint, &resp);
    Ok(())
}

pub fn pull_creator(client: &mut Client, db: &Db) -> Result<crate::creator::CreatorState, String> {
    let resp = client
        .call("GET", "/api/state?p=creator", None)
        .map_err(|e| e.to_string())?;
    if resp.status == 403 {
        let _ = db.set_meta("creator_forbidden", "1");
        return Err("创作仅管理员可用".into());
    }
    if resp.status >= 400 {
        return Err(format!("创作状态返回 {}", resp.status));
    }
    let state = crate::creator::parse_creator_state(&resp.body)?;
    db.set_meta("creator_state", &resp.body).map_err(|e| e.to_string())?;
    let _ = db.set_meta("creator_forbidden", "0");
    Ok(state)
}

pub fn post_creator(client: &mut Client, db: &Db, body: &serde_json::Value) -> Result<crate::creator::CreatorState, String> {
    let resp = client
        .call("POST", "/api/state?p=creator", Some(body.to_string().as_bytes()))
        .map_err(|e| e.to_string())?;
    if resp.status == 403 {
        return Err("创作仅管理员可用".into());
    }
    if resp.status >= 400 {
        return Err(crate::model::error_message(&resp.body).unwrap_or_else(|| format!("创作操作失败（{}）", resp.status)));
    }
    let value: serde_json::Value = serde_json::from_str(&resp.body).map_err(|e| e.to_string())?;
    if value.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        return Err(crate::model::error_message(&resp.body).unwrap_or_else(|| "创作操作失败".into()));
    }
    let state = crate::creator::parse_creator_value(&value)?;
    let cached = serde_json::json!({
        "ideas": value.get("ideas").cloned().unwrap_or(serde_json::json!([])),
        "tasks": value.get("tasks").cloned().unwrap_or(serde_json::json!([])),
        "webhookConfigured": value.get("webhookConfigured").and_then(|v| v.as_bool()).unwrap_or(false),
    });
    db.set_meta("creator_state", &cached.to_string()).map_err(|e| e.to_string())?;
    Ok(state)
}

pub fn pull_people(client: &mut Client, db: &Db) -> Result<(), String> {
    let mut stats = SyncStats::default();
    pull_people_stats(client, db, &mut stats)
}

fn pull_people_stats(client: &mut Client, db: &Db, stats: &mut SyncStats) -> Result<(), String> {
    let endpoint = "/people.json";
    let (resp, unchanged) = conditional_get(client, db, endpoint)?;
    if unchanged {
        stats.skipped += 1;
        return Ok(());
    }
    if resp.status >= 400 {
        return Ok(());
    }
    crate::people::parse_people(&resp.body)?;
    let prev = db.meta("people_json").ok().flatten().unwrap_or_default();
    if prev == resp.body {
        stats.skipped += 1;
    } else {
        if prev.is_empty() {
            stats.added += 1;
        } else {
            stats.updated += 1;
        }
        db.set_meta("people_json", &resp.body).map_err(|e| e.to_string())?;
        db.set_meta("people_cached_at", &now_ms().to_string())
            .map_err(|e| e.to_string())?;
    }
    remember_endpoint(db, endpoint, &resp);
    Ok(())
}

fn pull_search(client: &mut Client, db: &Db, stats: &mut SyncStats) -> Result<(), String> {
    let endpoint = "/api/feed?f=search";
    let (resp, unchanged) = conditional_get(client, db, endpoint)?;
    if unchanged {
        stats.skipped += 1;
        return Ok(());
    }
    if resp.status >= 400 {
        return Ok(());
    }
    let map = parse_search(&resp.body)?;
    for (id, text) in map {
        let prev = db.document(&id, "检索").ok().flatten().unwrap_or_default();
        if prev == text {
            stats.skipped += 1;
            continue;
        }
        if prev.is_empty() {
            stats.added += 1;
        } else {
            stats.updated += 1;
        }
        let _ = db.put_document(&id, "检索", &text);
    }
    remember_endpoint(db, endpoint, &resp);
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

fn is_admin(role: &str) -> bool {
    role.eq_ignore_ascii_case("admin")
}

fn reader_cache_dir(db: &Db) -> std::path::PathBuf {
    db.home.join("reader-cache")
}

fn cache_write(db: &Db, name: &str, bytes: &[u8]) {
    let dir = reader_cache_dir(db);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(name), bytes);
}

fn cache_read(db: &Db, name: &str) -> Option<Vec<u8>> {
    std::fs::read(reader_cache_dir(db).join(name)).ok()
}

pub fn pull_pub(client: &mut Client, db: &Db, role: &str) -> Result<crate::reader::PubIndex, String> {
    let mut stats = SyncStats::default();
    pull_pub_stats(client, db, role, &mut stats)
}

fn pull_pub_stats(
    client: &mut Client,
    db: &Db,
    role: &str,
    stats: &mut SyncStats,
) -> Result<crate::reader::PubIndex, String> {
    let paths: &[&str] = if is_admin(role) {
        &["/read/pub.json", "/api/fulltext?f=pub"]
    } else {
        &["/api/fulltext?f=pub", "/read/pub.json"]
    };
    let mut last_err = "无法读取阅读目录".to_string();
    for path in paths {
        match conditional_get(client, db, path) {
            Ok((resp, true)) => {
                stats.skipped += 1;
                if let Some(bytes) = cache_read(db, "pub.json") {
                    if let Ok(text) = String::from_utf8(bytes) {
                        return crate::reader::parse_pub(&text);
                    }
                }
                if resp.status < 400 {
                    if let Ok(index) = crate::reader::parse_pub(&resp.body) {
                        return Ok(index);
                    }
                }
            }
            Ok((resp, false)) if resp.status < 400 => {
                if let Ok(index) = crate::reader::parse_pub(&resp.body) {
                    cache_write(db, "pub.json", resp.body.as_bytes());
                    for (k, img) in &index.imgs {
                        let _ = db.put_image_index(k, img);
                    }
                    let mut rows = Vec::new();
                    for (id, item) in &index.items {
                        if let Some(sum) = &item.sum {
                            let prev = db.document(id, "sum").ok().flatten().unwrap_or_default();
                            if prev == sum.html {
                                stats.skipped += 1;
                            } else {
                                if prev.is_empty() {
                                    stats.added += 1;
                                } else {
                                    stats.updated += 1;
                                }
                                rows.push((id.clone(), "sum".into(), sum.html.clone()));
                            }
                        }
                        if let Some((reason, excerpt)) = &item.web_fail {
                            let note = format!(
                                "<p>没能提取出阅读模式（{reason}）</p><p>{}</p>",
                                excerpt.replace('<', "&lt;")
                            );
                            let prev = db.document(id, "webFail").ok().flatten().unwrap_or_default();
                            if prev != note {
                                rows.push((id.clone(), "webFail".into(), note));
                            }
                        }
                    }
                    let _ = db.put_documents(&rows);
                    remember_endpoint(db, path, &resp);
                    return Ok(index);
                }
                last_err = "阅读目录格式无效".into();
            }
            Ok((resp, false)) => last_err = format!("阅读目录返回 {}", resp.status),
            Err(e) => last_err = e,
        }
    }
    if let Some(bytes) = cache_read(db, "pub.json") {
        if let Ok(text) = String::from_utf8(bytes) {
            return crate::reader::parse_pub(&text);
        }
    }
    Err(last_err)
}

fn reader_key(client: &mut Client, db: &Db) -> Result<String, String> {
    if let Ok(Some(cached)) = db.meta("reader_key") {
        if !cached.is_empty() {
            return Ok(cached);
        }
    }
    let resp = client
        .call("GET", "/api/auth?op=readerkey", None)
        .map_err(|e| e.to_string())?;
    if resp.status >= 400 {
        return Err(format!("无法读取阅读密钥（{}）", resp.status));
    }
    let key = crate::reader::parse_readerkey(&resp.body).ok_or_else(|| "阅读密钥为空".to_string())?;
    let _ = db.set_meta("reader_key", &key);
    Ok(key)
}

fn load_gated_shard(
    client: &mut Client,
    db: &Db,
    shard: i64,
    key: &str,
) -> Result<serde_json::Value, String> {
    let plain_name = format!("g{shard}.json");
    if let Some(bytes) = cache_read(db, &plain_name) {
        if let Ok(v) = serde_json::from_slice(&bytes) {
            return Ok(v);
        }
    }
    let bin_name = format!("g{shard}.bin");
    if let Some(bytes) = cache_read(db, &bin_name) {
        if let Ok(plain) = crate::reader::decrypt_shard(&bytes, key) {
            if let Ok(v) = serde_json::from_slice(&plain) {
                cache_write(db, &plain_name, &plain);
                return Ok(v);
            }
        }
    }
    let path = format!("/read/g{shard}.bin");
    let resp = client.call("GET", &path, None).map_err(|e| e.to_string())?;
    if resp.status >= 400 {
        return Err(format!("无法下载全文分片（{}）", resp.status));
    }
    cache_write(db, &format!("g{shard}.bin"), &resp.bytes);
    let plain = crate::reader::decrypt_shard(&resp.bytes, key)?;
    cache_write(db, &plain_name, &plain);
    serde_json::from_slice(&plain).map_err(|e| e.to_string())
}

fn store_tabs(db: &Db, id: &str, tabs: &[(String, String)]) -> Result<(), String> {
    for (tab, body) in tabs {
        db.put_document(id, tab, body).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn precache_shards(client: &mut Client, db: &Db, ids: &[String]) -> Result<(), String> {
    let role = db.meta("role").ok().flatten().unwrap_or_default();
    if !is_admin(&role) {
        return Ok(());
    }
    let Some(index) = pull_pub(client, db, &role).ok() else {
        return Ok(());
    };
    let key = reader_key(client, db)?;
    let mut by_shard: HashMap<i64, Vec<String>> = HashMap::new();
    for id in ids {
        let ready = db.document(id, "full").ok().flatten().is_some()
            || db.document(id, "web").ok().flatten().is_some();
        if ready {
            continue;
        }
        if let Some(shard) = index.items.get(id).and_then(|item| item.g) {
            by_shard.entry(shard).or_default().push(id.clone());
        }
    }
    for (shard, shard_ids) in by_shard {
        let gated = load_gated_shard(client, db, shard, &key)?;
        let mut rows = Vec::new();
        for id in shard_ids {
            let (full, web) = crate::reader::gated_docs(&gated, &id);
            if let Some(doc) = full {
                rows.push((id.clone(), "full".into(), doc.html));
            }
            if let Some(doc) = web {
                rows.push((id, "web".into(), doc.html));
            }
        }
        let _ = db.put_documents(&rows);
    }
    Ok(())
}

fn doc_present(db: &Db, id: &str, tab: &str) -> bool {
    db.document(id, tab).ok().flatten().is_some_and(|body| !body.trim().is_empty())
}

fn reader_role(client: &mut Client, db: &Db) -> String {
    let role = db.meta("role").ok().flatten().unwrap_or_default();
    if !role.is_empty() {
        return role;
    }
    if let Ok(Some(account)) = me(client) {
        let _ = db.set_meta("role", &account.role);
        return account.role;
    }
    role
}

pub fn refresh_reader_catalog(client: &mut Client, db: &Db) -> Result<(), String> {
    for endpoint in ["/read/pub.json", "/api/fulltext?f=pub"] {
        let _ = db.clear_sync_meta(endpoint);
    }
    let _ = db.set_meta("reader_key", "");
    let role = reader_role(client, db);
    pull_pub(client, db, &role)?;
    if is_admin(&role) {
        let _ = reader_key(client, db)?;
    }
    Ok(())
}

pub fn fetch_article(client: &mut Client, db: &Db, id: &str, image_max: u64) -> Result<(), String> {
    fetch_article_inner(client, db, id, image_max, false)
}

pub fn refresh_article(client: &mut Client, db: &Db, id: &str, image_max: u64) -> Result<(), String> {
    fetch_article_inner(client, db, id, image_max, true)
}

fn fetch_article_inner(client: &mut Client, db: &Db, id: &str, image_max: u64, force: bool) -> Result<(), String> {
    let role = reader_role(client, db);
    let pub_index = pull_pub(client, db, &role).ok();
    let shard = pub_index.as_ref().and_then(|index| index.items.get(id)).and_then(|item| item.g);
    let needs_gated = shard.is_some() && (force || !doc_present(db, id, "full") || !doc_present(db, id, "web"));
    let have_any = ["sum", "full", "web"].iter().any(|tab| doc_present(db, id, tab));
    if have_any && !needs_gated && !force {
        let mut bodies = Vec::new();
        for tab in ["sum", "full", "web"] {
            if let Ok(Some(body)) = db.document(id, tab) {
                bodies.push(body);
            }
        }
        cache_images_parallel(client, db, id, &bodies, image_max, pub_index.as_ref(), &role);
        return Ok(());
    }
    if force {
        if let Some(shard) = shard {
            let _ = std::fs::remove_file(reader_cache_dir(db).join(format!("g{shard}.json")));
        }
    }
    if let Some(index) = &pub_index {
        if let Some(item) = index.items.get(id) {
            if let Some(sum) = &item.sum {
                db.put_document(id, "sum", &sum.html).map_err(|e| e.to_string())?;
            }
        }
    }

    if is_admin(&role) {
        if let Some(index) = &pub_index {
            if let Some(item) = index.items.get(id) {
                if let Some(shard) = item.g {
                    let key = reader_key(client, db)?;
                    let gated = load_gated_shard(client, db, shard, &key)?;
                    let (full, web) = crate::reader::gated_docs(&gated, id);
                    if let Some(doc) = full {
                        db.put_document(id, "full", &doc.html).map_err(|e| e.to_string())?;
                    }
                    if let Some(doc) = web {
                        db.put_document(id, "web", &doc.html).map_err(|e| e.to_string())?;
                    }
                }
            }
        }
    } else {
        let path = format!("/api/fulltext?id={id}");
        if let Ok(resp) = client.call("GET", &path, None) {
            if resp.status < 400 {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&resp.body) {
                    if crate::reader::looks_like_pub(&v) {
                        if let Ok(index) = crate::reader::parse_pub_value(&v) {
                            if let Some(item) = index.items.get(id) {
                                if let Some(sum) = &item.sum {
                                    let _ = db.put_document(id, "sum", &sum.html);
                                }
                            }
                        }
                    } else {
                        let tabs = parse_tabs(&resp.body).unwrap_or_default();
                        store_tabs(db, id, &tabs)?;
                    }
                }
            }
        }
    }

    // No prebuilt reader body: extract the article page when a normal URL exists.
    let missing = ["sum", "full", "web"]
        .iter()
        .all(|tab| !doc_present(db, id, tab));
    if missing {
        if let Ok(items) = db.load_items() {
            if let Some(item) = items.iter().find(|it| it.id == id) {
                if item.url.starts_with("http://") || item.url.starts_with("https://") {
                    let _ = fetch_external_article(client, db, id, &item.url, image_max);
                }
            }
        }
    }

    // Legacy mock / older servers still return Chinese aliases from /api/fulltext?id=.
    let missing = ["sum", "full", "web"]
        .iter()
        .all(|tab| db.document(id, tab).ok().flatten().is_none());
    if missing {
        let path = format!("/api/fulltext?id={id}");
        if let Ok(resp) = client.call("GET", &path, None) {
            if resp.status < 400 {
                let tabs = parse_tabs(&resp.body).unwrap_or_default();
                store_tabs(db, id, &tabs)?;
            }
        }
    }

    let mut bodies = Vec::new();
    for tab in ["sum", "full", "web"] {
        if let Ok(Some(body)) = db.document(id, tab) {
            bodies.push(body);
        }
    }
    cache_images_parallel(client, db, id, &bodies, image_max, pub_index.as_ref(), &role);
    Ok(())
}

fn cache_images_parallel(
    client: &Client,
    db: &Db,
    id: &str,
    bodies: &[String],
    image_max: u64,
    pub_index: Option<&crate::reader::PubIndex>,
    role: &str,
) {
    let mut jobs = Vec::new();
    for body in bodies {
        let doc = crate::html::parse_html(body);
        for key in doc.image_keys() {
            let cache_url = format!("img:{key}");
            if db.has_image(&crate::paths::fnv_key(&cache_url)).unwrap_or(false) {
                continue;
            }
            jobs.push(cache_url);
        }
        for src in markdown_image_srcs(body) {
            let url = if src.starts_with("http://") || src.starts_with("https://") {
                src
            } else if src.starts_with("img:") || (!src.contains('/') && !src.contains('.')) {
                format!("/api/fulltext?img={src}&id={id}")
            } else {
                src
            };
            let abs = absolute_url(&client.base, &url);
            if db.has_image(&crate::paths::fnv_key(&abs)).unwrap_or(false) {
                continue;
            }
            jobs.push(url);
        }
    }
    jobs.sort();
    jobs.dedup();
    if jobs.is_empty() {
        return;
    }
    let workers = jobs.len().clamp(1, 6);
    let home = db.home.clone();
    std::thread::scope(|scope| {
        for chunk in jobs.chunks(jobs.len().div_ceil(workers)) {
            let chunk = chunk.to_vec();
            let mut worker = client.clone();
            let home = home.clone();
            let id = id.to_string();
            let role = role.to_string();
            let index = pub_index.cloned();
            scope.spawn(move || {
                let Ok(db) = Db::open(&home) else { return };
                for job in chunk {
                    if job.starts_with("img:") {
                        let key = job.trim_start_matches("img:");
                        let _ = cache_one_reader_image(&mut worker, &db, &id, key, image_max, index.as_ref(), &role);
                    } else {
                        let _ = fetch_image(&mut worker, &db, &job, image_max);
                    }
                }
            });
        }
    });
}

fn cache_one_reader_image(
    client: &mut Client,
    db: &Db,
    id: &str,
    key: &str,
    image_max: u64,
    pub_index: Option<&crate::reader::PubIndex>,
    role: &str,
) -> Result<(), String> {
    let cache_url = format!("img:{key}");
    if db.has_image(&crate::paths::fnv_key(&cache_url)).unwrap_or(false) {
        return Ok(());
    }
    if is_admin(role) {
        if let Some(index) = pub_index {
            if let Some(img) = index.imgs.get(key).cloned().or_else(|| db.image_index(key).ok().flatten()) {
                if let Ok(bytes) = load_admin_image(client, db, &img) {
                    let _ = db.put_image(&cache_url, &bytes, image_max);
                    return Ok(());
                }
            }
        }
    }
    let path = format!("/api/fulltext?img={key}&id={id}");
    fetch_image_as(client, db, &path, &cache_url, image_max)
}

fn load_admin_image(client: &mut Client, db: &Db, img: &crate::reader::ImgRef) -> Result<Vec<u8>, String> {
    let name = format!("i{}.bin", img.shard);
    let shard = if let Some(bytes) = cache_read(db, &name) {
        bytes
    } else {
        let path = format!("/read/i{}.bin", img.shard);
        let resp = client.call("GET", &path, None).map_err(|e| e.to_string())?;
        if resp.status >= 400 {
            return Err("无法下载图片分片".into());
        }
        cache_write(db, &name, &resp.bytes);
        resp.bytes
    };
    Ok(crate::reader::slice_image(&shard, img)?.to_vec())
}

fn fetch_image_as(
    client: &mut Client,
    db: &Db,
    path_or_url: &str,
    cache_url: &str,
    image_max: u64,
) -> Result<(), String> {
    let key = crate::paths::fnv_key(cache_url);
    if db.has_image(&key).unwrap_or(false) {
        return Ok(());
    }
    let url = absolute_url(&client.base, path_or_url);
    let resp = client.call("GET", &url, None).map_err(|e| e.to_string())?;
    if resp.status >= 400 || !looks_like_image(&resp.bytes, &resp.content_type) {
        return Err("不是图片".into());
    }
    db.put_image(cache_url, &resp.bytes, image_max)
        .map_err(|e| e.to_string())?;
    Ok(())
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
    if db.has_image(&key).unwrap_or(false) {
        return Ok(());
    }
    let resp = client.call("GET", &url, None).map_err(|e| e.to_string())?;
    if resp.status >= 400 || !looks_like_image(&resp.bytes, &resp.content_type) {
        return Err("不是图片".into());
    }
    db.put_image(&url, &resp.bytes, image_max).map_err(|e| e.to_string())?;
    Ok(())
}

fn cache_posters(
    client: &mut Client,
    db: &Db,
    limit: usize,
    image_max: u64,
    stats: &mut SyncStats,
) -> Result<(), String> {
    let items = db.load_items().map_err(|e| e.to_string())?;
    for item in items.iter().take(limit) {
        if let Some(path) = item.media_path() {
            let url = absolute_url(&client.base, path);
            let key = crate::paths::fnv_key(&url);
            if db.has_image(&key).unwrap_or(false) {
                stats.skipped += 1;
                continue;
            }
            let _ = fetch_image(client, db, path, image_max);
        }
    }
    Ok(())
}

/// Open item first, then the visible list, then unread items in feed order, then the rest.
pub fn reading_order_ids(
    items: &[crate::model::Item],
    read: &std::collections::HashMap<String, crate::model::ReadRec>,
    prefer: &[String],
) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in prefer {
        if !id.is_empty() && seen.insert(id.clone()) {
            out.push(id.clone());
        }
    }
    for unread_only in [true, false] {
        for item in items {
            let is_read = read.get(&item.id).map(|r| r.read).unwrap_or(false);
            if unread_only == is_read {
                continue;
            }
            if seen.insert(item.id.clone()) {
                out.push(item.id.clone());
            }
        }
    }
    out
}

pub fn precache_reading_order(
    client: &mut Client,
    db: &Db,
    prefer: &[String],
    limit: usize,
    image_max: u64,
    mut on_progress: impl FnMut(usize, usize, &str),
) -> Result<usize, String> {
    let items = db.load_items().map_err(|e| e.to_string())?;
    let read = db.load_read().unwrap_or_default();
    let mut ids = reading_order_ids(&items, &read, prefer);
    if limit > 0 && ids.len() > limit {
        ids.truncate(limit);
    }
    let total = ids.len();
    let mut done = 0usize;
    let _ = precache_shards(client, db, &ids);
    for id in &ids {
        on_progress(done, total, id);
        let had_gated = doc_present(db, id, "full") || doc_present(db, id, "web");
        let had_sum = doc_present(db, id, "sum");
        if had_gated {
            done += 1;
            continue;
        }
        if had_sum {
            // Summary alone is not a finished reader version when a gated shard exists.
            if fetch_article(client, db, id, image_max).is_ok()
                && (doc_present(db, id, "full") || doc_present(db, id, "web") || doc_present(db, id, "sum"))
            {
                done += 1;
            }
            continue;
        }
        if fetch_article(client, db, id, image_max).is_ok() {
            done += 1;
        }
    }
    on_progress(done, total, "");
    let _ = db.set_meta("precache_done", &done.to_string());
    let _ = db.set_meta(
        "precache_status",
        &format!("已按阅读顺序缓存 {done}/{total} 篇"),
    );
    Ok(done)
}

pub fn fetch_external_article(client: &mut Client, db: &Db, id: &str, url: &str, image_max: u64) -> Result<(), String> {
    if db.document(id, "web").ok().flatten().is_some() || db.document(id, "full").ok().flatten().is_some() {
        return Ok(());
    }
    let resp = client.call("GET", url, None).map_err(|e| e.to_string())?;
    if resp.status >= 400 {
        return Err(format!("原文返回 {}", resp.status));
    }
    let html = extract_article_html(&resp.body, url);
    if crate::html::extract_plain_html_text(&html).chars().count() < 80 {
        return Err("原文站点没有给出可阅读的正文".into());
    }
    db.put_document(id, "web", &html).map_err(|e| e.to_string())?;
    let _ = image_max;
    Ok(())
}

fn extract_article_html(html: &str, base: &str) -> String {
    let doc = scraper::Html::parse_document(html);
    let selectors = ["article", "main", "[role=main]", ".post-content", ".article", "#content"];
    let mut best = String::new();
    for sel in selectors {
        if let Ok(selector) = scraper::Selector::parse(sel) {
            if let Some(node) = doc.select(&selector).next() {
                let inner = node.inner_html();
                if inner.len() > best.len() {
                    best = inner;
                }
            }
        }
    }
    if best.len() < 200 {
        if let Ok(selector) = scraper::Selector::parse("body") {
            if let Some(node) = doc.select(&selector).next() {
                best = node.inner_html();
            }
        }
    }
    let cleaned = strip_noise(&best);
    absolutize_refs(&cleaned, base)
}

fn strip_noise(html: &str) -> String {
    let mut out = html.to_string();
    for tag in ["script", "style", "noscript", "iframe"] {
        loop {
            let lower = out.to_ascii_lowercase();
            let open = format!("<{tag}");
            let close = format!("</{tag}>");
            let Some(start) = lower.find(&open) else { break };
            let Some(rel) = lower[start..].find(&close) else { break };
            let end = start + rel + close.len();
            out.replace_range(start..end, "");
        }
    }
    out
}

fn absolutize_refs(html: &str, base: &str) -> String {
    let Ok(base) = url::Url::parse(base) else { return html.to_string() };
    let mut out = String::new();
    let mut rest = html;
    while let Some(at) = rest.find("src=\"") {
        out.push_str(&rest[..at + 5]);
        rest = &rest[at + 5..];
        let Some(end) = rest.find('"') else { break };
        let src = &rest[..end];
        let abs = base.join(src).map(|u| u.to_string()).unwrap_or_else(|_| src.to_string());
        out.push_str(&abs);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

pub fn translate_texts(client: &mut Client, texts: &[String]) -> Result<Vec<Option<String>>, String> {
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for chunk in texts.chunks(8) {
        let body = serde_json::json!({ "texts": chunk });
        let resp = client
            .call("POST", "/api/state?p=translate", Some(body.to_string().as_bytes()))
            .map_err(|e| e.to_string())?;
        if resp.status >= 400 {
            return Err(crate::model::error_message(&resp.body).unwrap_or_else(|| format!("翻译失败（{}）", resp.status)));
        }
        let v: serde_json::Value = serde_json::from_str(&resp.body).map_err(|e| e.to_string())?;
        let arr = v.get("out").and_then(|x| x.as_array()).cloned().unwrap_or_default();
        for item in arr {
            out.push(item.as_str().map(|s| s.to_string()));
        }
    }
    Ok(out)
}

pub fn precache(client: &mut Client, db: &Db, n: usize, image_max: u64) -> Result<usize, String> {
    let mut stats = SyncStats::default();
    precache_stats(client, db, n, image_max, &mut stats)
}

fn precache_stats(
    client: &mut Client,
    db: &Db,
    n: usize,
    image_max: u64,
    stats: &mut SyncStats,
) -> Result<usize, String> {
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
    let _ = precache_shards(client, db, &ids);
    for id in &ids {
        let had_sum = db.document(id, "sum").ok().flatten().is_some();
        if fetch_article(client, db, id, image_max).is_ok() {
            done += 1;
            if had_sum {
                stats.skipped += 1;
            }
        }
        if let Some(item) = items.iter().find(|it| &it.id == id) {
            if let Some(path) = item.media_path() {
                let url = absolute_url(&client.base, path);
                let key = crate::paths::fnv_key(&url);
                if db.has_image(&key).unwrap_or(false) {
                    stats.skipped += 1;
                } else {
                    let _ = fetch_image(client, db, path, image_max);
                }
            }
        }
    }
    let _ = pull_people_stats(client, db, stats);
    let _ = db.set_meta("precache_done", &done.to_string());
    let _ = db.set_meta(
        "precache_status",
        &format!("已预缓存 {done} 篇摘要/全文、封面，以及观点 people.json"),
    );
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
    fn reading_order_puts_open_and_unread_first() {
        let items = vec![
            crate::model::Item { id: "read1".into(), ..crate::model::Item::default() },
            crate::model::Item { id: "unread1".into(), ..crate::model::Item::default() },
            crate::model::Item { id: "unread2".into(), ..crate::model::Item::default() },
        ];
        let mut read = std::collections::HashMap::new();
        read.insert("read1".into(), crate::model::ReadRec { read: true, at: 1, how: "manual".into(), dirty: false });
        let order = reading_order_ids(&items, &read, &["unread2".into()]);
        assert_eq!(order, vec!["unread2", "unread1", "read1"]);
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
        assert!(db.set_progress("ab32ee925d", 12, 400).is_err());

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
        assert!(docs.get(&("ab32ee925d".into(), "sum".into())).unwrap().contains("离线摘要"));
        assert!(docs.get(&("ab32ee925d".into(), "full".into())).unwrap().contains("译文段落"));
        let hits = db.search_ids("国际象棋").unwrap();
        assert!(hits.iter().any(|id| id == "ab32ee925d"));
        let posted = seen.lock().unwrap().clone();
        assert!(posted.iter().any(|l| l.starts_with("POST /api/read")), "{posted:?}");
        assert!(posted.iter().any(|l| l.starts_with("POST /api/todo")));
        assert!(
            posted.iter().all(|l| !l.starts_with("POST /api/progress")),
            "article scroll must stay local: {posted:?}"
        );
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn admin_pipeline_decrypts_gated_shard_into_full_and_web() {
        let key = "admin-reader-key";
        let gated = r#"{"e8facf02c1":{"full":{"html":"<h2>原文译文</h2><p>完整段落</p>","chars":8,"mins":1,"props":{}},"web":{"html":"<p>原网页段落</p>","chars":5,"mins":1,"props":{}}}}"#;
        let packed = crate::reader::encrypt_shard(gated.as_bytes(), key, [3u8; 12]).unwrap();
        let pub_json = r#"{"v":1,"imgs":{},"items":{"e8facf02c1":{"tabs":["sum","full","web"],"g":1,"rt":27,"sum":{"html":"<h2>核心观点</h2><p>摘要段落</p>","chars":8,"mins":1,"props":{}}}}}"#;
        let server = spawn(move |req| {
            if req.path.starts_with("/api/auth?op=readerkey") {
                return HttpResp::json(200, &format!(r#"{{"key":"{key}"}}"#));
            }
            if req.path.starts_with("/read/pub.json") {
                return HttpResp::json(200, pub_json);
            }
            if req.path.starts_with("/read/g1.bin") {
                return HttpResp::bytes(200, "application/octet-stream", packed.clone());
            }
            HttpResp::json(404, r#"{"error":"not found"}"#)
        });
        let home = tmp();
        let db = Db::open(&home).unwrap();
        db.set_meta("role", "admin").unwrap();
        let mut client = Client::new(server.url.clone(), CookieJar::default()).unwrap();
        fetch_article(&mut client, &db, "e8facf02c1", 10_000_000).unwrap();
        let docs = db.load_documents().unwrap();
        assert!(docs[&("e8facf02c1".into(), "sum".into())].contains("摘要段落"));
        assert!(docs[&("e8facf02c1".into(), "full".into())].contains("完整段落"));
        assert!(docs[&("e8facf02c1".into(), "web".into())].contains("原网页段落"));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn cached_summary_still_decrypts_full_and_web() {
        let key = "admin-reader-key";
        let gated = r#"{"e8facf02c1":{"full":{"html":"<h2>原文译文</h2><p>完整段落</p>","chars":8,"mins":1,"props":{}},"web":{"html":"<p>原网页段落</p>","chars":5,"mins":1,"props":{}}}}"#;
        let packed = crate::reader::encrypt_shard(gated.as_bytes(), key, [3u8; 12]).unwrap();
        let pub_json = r#"{"v":1,"imgs":{},"items":{"e8facf02c1":{"tabs":["sum","full","web"],"g":1,"rt":27,"sum":{"html":"<h2>核心观点</h2><p>摘要段落</p>","chars":8,"mins":1,"props":{}}}}}"#;
        let server = spawn(move |req| {
            if req.path.starts_with("/api/auth?op=readerkey") {
                return HttpResp::json(200, &format!(r#"{{"key":"{key}"}}"#));
            }
            if req.path.starts_with("/read/pub.json") {
                return HttpResp::json(200, pub_json);
            }
            if req.path.starts_with("/read/g1.bin") {
                return HttpResp::bytes(200, "application/octet-stream", packed.clone());
            }
            HttpResp::json(404, r#"{"error":"not found"}"#)
        });
        let home = tmp();
        let db = Db::open(&home).unwrap();
        db.set_meta("role", "admin").unwrap();
        db.put_document("e8facf02c1", "sum", "<h2>核心观点</h2><p>摘要段落</p>").unwrap();
        let mut client = Client::new(server.url.clone(), CookieJar::default()).unwrap();
        fetch_article(&mut client, &db, "e8facf02c1", 10_000_000).unwrap();
        let docs = db.load_documents().unwrap();
        assert!(docs[&("e8facf02c1".into(), "full".into())].contains("完整段落"));
        assert!(docs[&("e8facf02c1".into(), "web".into())].contains("原网页段落"));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn member_pipeline_keeps_pub_sum_and_fulltext_web() {
        let server = spawn(|req| {
            if req.path.starts_with("/api/fulltext?f=pub") {
                return HttpResp::json(
                    200,
                    r#"{"v":1,"imgs":{},"items":{"85f4bae9d7":{"tabs":["sum","web"],"g":2,"sum":{"html":"<p>会员摘要</p>","chars":4,"mins":1,"props":{}}}}}"#,
                );
            }
            if req.path.starts_with("/api/fulltext?id=85f4bae9d7") {
                return HttpResp::json(200, r#"{"web":{"html":"<p>会员原网页</p>","chars":5,"mins":1,"props":{}}}"#);
            }
            HttpResp::json(404, r#"{"error":"not found"}"#)
        });
        let home = tmp();
        let db = Db::open(&home).unwrap();
        db.set_meta("role", "member").unwrap();
        let mut client = Client::new(server.url.clone(), CookieJar::default()).unwrap();
        fetch_article(&mut client, &db, "85f4bae9d7", 10_000_000).unwrap();
        let docs = db.load_documents().unwrap();
        assert!(docs[&("85f4bae9d7".into(), "sum".into())].contains("会员摘要"));
        assert!(docs[&("85f4bae9d7".into(), "web".into())].contains("会员原网页"));
        let _ = std::fs::remove_dir_all(home);
    }

    fn feed_body(extra: bool) -> String {
        let mut items = vec![serde_json::json!({
            "id": "aaaaaaaaaa",
            "date": "2026-12-18",
            "title": "第一篇",
            "source": "links",
            "type": "article",
            "takeaway": "摘要一"
        })];
        if extra {
            items.push(serde_json::json!({
                "id": "bbbbbbbbbb",
                "date": "2026-12-19",
                "title": "第二篇",
                "source": "links",
                "type": "article",
                "takeaway": "摘要二"
            }));
        }
        serde_json::json!({
            "updated": "2026-12-19",
            "items": items,
            "topics": []
        })
        .to_string()
    }

    #[test]
    fn second_sync_skips_unchanged_payloads_and_one_new_item_writes_once() {
        let feed = Arc::new(Mutex::new(feed_body(false)));
        let feed2 = feed.clone();
        let server = spawn(move |req| {
            let inm = req.headers.get("if-none-match").cloned().unwrap_or_default();
            if req.path.starts_with("/api/auth?op=me") {
                return HttpResp::json(
                    200,
                    r#"{"user":{"username":"reader","role":"member","status":"active"},"via":"session"}"#,
                );
            }
            let (etag, body) = if req.path.starts_with("/api/feed?f=items") {
                let body = feed2.lock().unwrap().clone();
                let etag = if body.contains("bbbbbbbbbb") { "\"feed-2\"" } else { "\"feed-1\"" };
                (etag.to_string(), body)
            } else if req.path.starts_with("/api/feed?f=search") {
                ("\"search-1\"".into(), r#"{"v":1,"items":{}}"#.into())
            } else if req.path.starts_with("/people.json") {
                ("\"people-1\"".into(), r#"{"topics":[],"people":[],"items":[]}"#.into())
            } else if req.path.starts_with("/topics.json") {
                ("\"topics-1\"".into(), "[]".into())
            } else if req.path.starts_with("/api/fulltext?f=pub") || req.path.starts_with("/read/pub.json") {
                ("\"pub-1\"".into(), r#"{"v":1,"items":{},"imgs":{}}"#.into())
            } else if req.path.starts_with("/api/state") {
                return HttpResp::json(200, r#"{"parts":{"read":{"items":{}},"todo":{"items":[]}}}"#);
            } else if req.path.starts_with("/api/progress") {
                return HttpResp::json(200, r#"{"items":{}}"#);
            } else {
                return HttpResp::json(404, r#"{"error":"missing"}"#);
            };
            if inm == etag {
                let mut resp = HttpResp::json(304, "");
                resp.headers.push(("etag".into(), etag));
                return resp;
            }
            let mut resp = HttpResp::json(200, &body);
            resp.headers.push(("etag".into(), etag));
            resp
        });

        let home = tmp();
        let db = Db::open(&home).unwrap();
        let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
        let first = sync_all(&mut client, &db, 0, 1024 * 1024, false);
        assert!(first.online, "{}", first.message);
        assert_eq!(db.load_items().unwrap().len(), 1);
        assert!(first.stats.added >= 1, "{}", first.message);

        let second = sync_all(&mut client, &db, 0, 1024 * 1024, false);
        assert!(second.message.contains("增量同步"), "{}", second.message);
        assert_eq!(second.stats.added, 0, "{}", second.message);
        assert_eq!(second.stats.updated, 0, "{}", second.message);
        assert!(second.stats.skipped >= 1, "{}", second.message);
        assert_eq!(db.load_items().unwrap().len(), 1);

        *feed.lock().unwrap() = feed_body(true);
        let third = sync_all(&mut client, &db, 0, 1024 * 1024, false);
        assert_eq!(third.stats.added, 1, "{}", third.message);
        assert_eq!(db.load_items().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn creator_actions_roundtrip_against_mock_contract() {
        use crate::api::mock::{spawn, HttpResp};
        use crate::creator::{create_task_body, save_idea_body, ItemSnapshot};
        let state = std::sync::Arc::new(std::sync::Mutex::new(serde_json::json!({
            "ideas": [],
            "tasks": [],
            "webhookConfigured": true
        })));
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let state_h = state.clone();
        let seen_h = seen.clone();
        let server = spawn(move |req| {
            if req.path.starts_with("/api/state?p=creator") && req.method == "GET" {
                return HttpResp::json(200, &state_h.lock().unwrap().to_string());
            }
            if req.path.starts_with("/api/state?p=creator") && req.method == "POST" {
                let body: serde_json::Value = serde_json::from_str(&req.body).unwrap_or(serde_json::json!({}));
                let action = body.get("action").and_then(|v| v.as_str()).unwrap_or("").to_string();
                seen_h.lock().unwrap().push(action.clone());
                let mut doc = state_h.lock().unwrap();
                match action.as_str() {
                    "save_idea" => {
                        let mut stored = body.get("idea").cloned().unwrap_or(serde_json::json!({}));
                        stored["id"] = serde_json::json!("i1");
                        stored["status"] = serde_json::json!("pooled");
                        stored["createdAt"] = serde_json::json!("2026-12-20T01:25:15.000Z");
                        doc["ideas"] = serde_json::json!([stored]);
                    }
                    "create_task" => {
                        doc["tasks"] = serde_json::json!([{
                            "id": "t1",
                            "title": "样例",
                            "platform": "Letterboxd",
                            "style": "纸面志",
                            "angle": "从一个数字讲起",
                            "status": "review",
                            "draftTitle": "草稿标题",
                            "draftBody": "草稿正文",
                            "draftImages": [{"url": "https://example.test/cover.png", "alt": "封面"}],
                            "coverThumbUrl": "https://example.test/cover.png",
                            "createdAt": "2026-12-20T01:26:00.000Z"
                        }]);
                    }
                    "submit_revision" => doc["tasks"][0]["status"] = serde_json::json!("revising"),
                    "approve_publish" => {
                        doc["tasks"][0]["status"] = serde_json::json!("publishing");
                        doc["tasks"][0]["rating"] = body.get("rating").cloned().unwrap_or(serde_json::json!(null));
                    }
                    "update_task" => doc["tasks"][0]["status"] = serde_json::json!("canceled"),
                    "delete_task" => doc["tasks"] = serde_json::json!([]),
                    "archive_idea" => doc["ideas"][0]["status"] = serde_json::json!("archived"),
                    "delete_idea" => doc["ideas"] = serde_json::json!([]),
                    _ => return HttpResp::json(400, r#"{"error":"unknown action"}"#),
                }
                let mut out = doc.clone();
                out["ok"] = serde_json::json!(true);
                return HttpResp::json(200, &out.to_string());
            }
            HttpResp::json(404, r#"{"error":"not found"}"#)
        });
        let home = tmp();
        let db = Db::open(&home).unwrap();
        let mut client = Client::new(server.url.clone(), CookieJar::default()).unwrap();
        assert!(pull_creator(&mut client, &db).unwrap().ideas.is_empty());
        let snap = ItemSnapshot {
            id: "e8facf02c1".into(),
            title: "样例".into(),
            source: "links".into(),
            url: "https://example.test/a".into(),
            date: "2026-12-18".into(),
            topic: String::new(),
        };
        let saved = post_creator(
            &mut client,
            &db,
            &save_idea_body(None, &["e8facf02c1".into()], &[snap.clone()], "", "从一个数字讲起", "反差", "item:e8facf02c1", &["Letterboxd".into()], "纸面志"),
        )
        .unwrap();
        assert_eq!(saved.ideas.len(), 1);
        assert!(saved.ideas[0].created_at > 0);
        let created = post_creator(
            &mut client,
            &db,
            &create_task_body("样例", "Letterboxd", "纸面志", "从一个数字讲起", &["e8facf02c1".into()], &[snap], &["i1".into()]),
        )
        .unwrap();
        assert_eq!(created.tasks[0].draft_images[0].alt, "封面");
        assert_eq!(post_creator(&mut client, &db, &serde_json::json!({"action":"submit_revision","id":"t1","text":"再短一点"})).unwrap().tasks[0].status, "revising");
        state.lock().unwrap()["tasks"][0]["status"] = serde_json::json!("review");
        let approved = post_creator(&mut client, &db, &serde_json::json!({"action":"approve_publish","taskId":"t1","rating":4.5})).unwrap();
        assert_eq!(approved.tasks[0].rating, Some(4.5));
        assert_eq!(post_creator(&mut client, &db, &serde_json::json!({"action":"update_task","id":"t1","patch":{"status":"canceled"}})).unwrap().tasks[0].status, "canceled");
        assert!(post_creator(&mut client, &db, &serde_json::json!({"action":"delete_task","id":"t1"})).unwrap().tasks.is_empty());
        assert_eq!(post_creator(&mut client, &db, &serde_json::json!({"action":"archive_idea","id":"i1"})).unwrap().ideas[0].status, "archived");
        assert!(post_creator(&mut client, &db, &serde_json::json!({"action":"delete_idea","id":"i1"})).unwrap().ideas.is_empty());
        let actions = seen.lock().unwrap().clone();
        for need in ["save_idea", "create_task", "submit_revision", "approve_publish", "update_task", "delete_task", "archive_idea", "delete_idea"] {
            assert!(actions.iter().any(|a| a == need), "missing {need}");
        }
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn external_article_extracts_main_text() {
        use crate::api::mock::{spawn, HttpResp};
        let server = spawn(|_req| HttpResp {
            status: 200,
            headers: vec![("content-type".into(), "text/html".into())],
            body: "<html><body><article><h1>观点标题</h1><p>这是一段足够长的观点正文，用来确认站外文章可以在应用内提取并缓存，而不是只能跳到浏览器里阅读。</p><p>第二段继续说明背景、判断和结论，保证提取结果超过最短正文长度。</p></article></body></html>".as_bytes().to_vec(),
        });
        let home = tmp();
        let db = Db::open(&home).unwrap();
        let mut client = Client::new(server.url.clone(), CookieJar::default()).unwrap();
        fetch_external_article(&mut client, &db, "people-1", &server.url, 1024 * 1024).unwrap();
        let body = db.document("people-1", "web").unwrap().unwrap();
        assert!(body.contains("观点正文"), "{body}");
        let _ = std::fs::remove_dir_all(home);
    }
}
