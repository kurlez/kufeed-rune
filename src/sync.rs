use std::collections::HashMap;

use crate::api::{looks_like_image, ApiError, Client, RawResp};
use crate::model::{
    account_from_me, parse_feed, parse_progress_map, parse_read_map, parse_search,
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

// Results stay with the sync that started the request. A validator for a new
// payload is committed only after the corresponding SQLite update succeeds.
struct Download {
    resp: RawResp,
    unchanged: bool,
    meta: Option<SyncMeta>,
}

fn download(client: &mut Client, db: Option<&Db>, endpoint: &str, prev: SyncMeta) -> Result<Download, String> {
    let request = |client: &mut Client| {
        client.call_conditional("GET", endpoint, None, &prev.etag, &prev.last_modified).map_err(|e| e.to_string())
    };
    let mut resp = request(client)?;
    if resp.status == 401 && db.is_some_and(|db| renew_session(client, db)) {
        resp = request(client)?;
    }
    if resp.status >= 400 {
        return Err(format!("{endpoint} 返回 {}", resp.status));
    }
    let hash = if resp.status == 304 { prev.body_hash.clone() } else { body_hash(&resp.bytes) };
    let unchanged = resp.status == 304 || hash == prev.body_hash;
    let mut next = SyncMeta { etag: resp.etag.clone(), last_modified: resp.last_modified.clone(), body_hash: hash };
    if unchanged {
        if next.etag.is_empty() {
            next.etag.clone_from(&prev.etag);
        }
        if next.last_modified.is_empty() {
            next.last_modified.clone_from(&prev.last_modified);
        }
    }
    let changed = !unchanged || next.etag != prev.etag || next.last_modified != prev.last_modified;
    Ok(Download { resp, unchanged, meta: changed.then_some(next) })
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

enum Session {
    Active(Account),
    Unauthorized(String),
}

// A session alone is insufficient for pending applicants. Check status
// before storing new credentials or syncing a restored account.
fn check_account(client: &mut Client, account: Option<Account>) -> Session {
    let message = if let Some(account) = account {
        match account.status.trim() {
            // Older servers omit the status field.
            "" | "active" | "approved" => return Session::Active(account),
            "pending" => "等待审批，通过后请重新登录。",
            "suspended" | "disabled" => "账号已停用，请联系站长。",
            _ => "账号暂时无法使用，请联系站长。",
        }
    } else {
        "需要重新登录"
    };
    client.jar.clear();
    Session::Unauthorized(message.into())
}

pub fn login(client: &mut Client, username: &str, password: &str) -> Result<Account, String> {
    let body = serde_json::json!({
        "username": username.trim(),
        "password": password,
        "device": "每日推荐桌面端",
    });
    let resp =
        client.call("POST", "/api/auth?op=login", Some(body.to_string().as_bytes())).map_err(|e| e.to_string())?;
    if resp.status != 200 {
        client.jar.clear();
        return Err(crate::model::error_message(&resp.body).unwrap_or_else(|| "用户名或口令错误".into()));
    }
    let session = match account_from_me(&resp.body)? {
        Some(account) => check_account(client, Some(account)),
        None => checked_session(client, None)?,
    };
    match session {
        Session::Active(account) => Ok(account),
        Session::Unauthorized(reason) => Err(reason),
    }
}

pub fn logout(client: &mut Client) {
    let _ = client.call("POST", "/api/auth?op=logout", Some(b"{}"));
    client.jar.clear();
}

pub fn restore_session(client: &mut Client) -> Result<Option<Account>, String> {
    match checked_session(client, None)? {
        Session::Active(account) => Ok(Some(account)),
        Session::Unauthorized(_) => Ok(None),
    }
}

pub(crate) fn session_path(home: &std::path::Path) -> std::path::PathBuf {
    home.join("session.cookies.json")
}

/// Renew an expired session and save it at once. Refresh tokens may work only
/// once, so workers sharing a library must share the result as well.
fn renew_session(client: &mut Client, db: &Db) -> bool {
    let lock = loading::resource_lock(db, "session");
    let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    let path = session_path(&db.home);
    // Signing out removes the file. Never bring that session back.
    if !path.exists() {
        return false;
    }
    let saved = crate::api::CookieJar::load(&path);
    if !saved.is_empty() && saved != client.jar {
        client.jar = saved;
        return true;
    }
    let result = client.call("POST", "/api/auth?op=refresh", Some(b"{}"));
    if !result.is_ok_and(|resp| (200..300).contains(&resp.status)) || !path.exists() {
        return false;
    }
    client.jar.save(&path).is_ok()
}

/// The same renewal for a sync, which also needs the account and must tell a
/// rejected session from a network failure.
fn renew_account(client: &mut Client, db: &Db) -> Result<Option<Account>, String> {
    let lock = loading::resource_lock(db, "session");
    let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    let path = session_path(&db.home);
    let saved = crate::api::CookieJar::load(&path);
    if !saved.is_empty() && saved != client.jar {
        let old = std::mem::replace(&mut client.jar, saved);
        match me(client) {
            Ok(Some(account)) => return Ok(Some(account)),
            Ok(None) => {}
            Err(err) => {
                client.jar = old;
                return Err(err.to_string());
            }
        }
    }
    let account = refresh_then_me(client)?;
    if account.is_some() && path.exists() {
        client.jar.save(&path)?;
    }
    Ok(account)
}

/// A reader request that renews the session once if it expired since the last
/// sync. Otherwise articles stay unavailable until the next sync.
fn get_renewing(client: &mut Client, db: &Db, path: &str) -> Result<RawResp, String> {
    let resp = client.call("GET", path, None).map_err(|e| e.to_string())?;
    if resp.status == 401 && renew_session(client, db) {
        return client.call("GET", path, None).map_err(|e| e.to_string());
    }
    Ok(resp)
}

fn checked_session(client: &mut Client, db: Option<&Db>) -> Result<Session, String> {
    let account = match me(client) {
        Ok(Some(account)) => Some(account),
        Ok(None) => match db {
            Some(db) => renew_account(client, db)?,
            None => refresh_then_me(client)?,
        },
        Err(ApiError::Status { code: 403, .. }) => None,
        Err(e) => return Err(e.to_string()),
    };
    Ok(check_account(client, account))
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
    let resp = client.call("POST", "/api/auth?op=refresh", Some(b"{}")).map_err(|e| e.to_string())?;
    if resp.status == 401 || resp.status == 403 {
        return Ok(None);
    }
    if resp.status >= 400 {
        return Err(format!("刷新会话失败（{}）", resp.status));
    }
    match me(client) {
        Err(ApiError::Status { code: 403, .. }) => Ok(None),
        other => other.map_err(|e| e.to_string()),
    }
}

pub fn sync_all(client: &mut Client, db: &Db, precache_n: usize, image_max: u64, do_precache: bool) -> SyncOutcome {
    sync_all_with_feed(client, db, precache_n, image_max, do_precache, |_| {})
}

pub fn sync_all_with_feed(
    client: &mut Client,
    db: &Db,
    precache_n: usize,
    image_max: u64,
    do_precache: bool,
    on_feed: impl FnOnce(&Db),
) -> SyncOutcome {
    let account = match checked_session(client, Some(db)) {
        Ok(Session::Active(account)) => account,
        Ok(Session::Unauthorized(message)) => {
            return SyncOutcome {
                online: true,
                unauthorized: true,
                account: None,
                message,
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

    let result = sync_account(client, db, account, on_feed);
    if do_precache && result.online && !result.unauthorized {
        let _ = precache_reading_order(client, db, &[], precache_n, image_max, |_, _, _| {});
    }
    result
}

// Login already obtained a verified active account. Reuse it for that first
// sync only. Subsequent syncs always revalidate the session.
pub(crate) fn sync_account(client: &mut Client, db: &Db, account: Account, on_feed: impl FnOnce(&Db)) -> SyncOutcome {
    if db.meta("username").ok().flatten().is_some_and(|user| !user.is_empty() && user != account.username) {
        client.jar.clear();
        return SyncOutcome {
            online: true,
            unauthorized: true,
            account: None,
            message: "账号已变化，请重新登录以切换本地资料库".into(),
            flushed: 0,
            stats: SyncStats::default(),
        };
    }
    // Invalidate HTTP validators when changing servers, accounts or roles.
    let scope = format!("{}\n{}\n{}", client.base, account.username, account.role);
    if db.meta("metadata_scope").ok().flatten().as_ref() != Some(&scope) {
        for endpoint in ["/api/feed?f=items", "/topics.json", "/api/feed?f=search", "/people.json"] {
            let _ = db.clear_sync_meta(endpoint);
        }
        let _ = db.set_meta("metadata_scope", &scope);
    }
    if db.meta("role").ok().flatten().as_ref() != Some(&account.role) {
        let _ = db.set_meta("role", &account.role);
    }
    let mut stats = SyncStats::default();
    let flushed = match sync_feed_and_state(client, db, &account.role, &mut stats, on_feed) {
        Ok(count) => count,
        Err(err) => {
            return SyncOutcome {
                online: false,
                unauthorized: false,
                account: Some(account),
                message: format!("同步失败，继续使用本地缓存：{err}"),
                flushed: 0,
                stats,
            };
        }
    };
    let _ = db.set_meta("last_sync", &now_ms().to_string());
    SyncOutcome {
        online: true,
        unauthorized: false,
        account: Some(account),
        message: if db.has_pending().unwrap_or(false) {
            format!("{} · 部分本地更改等待重试", stats.summary())
        } else {
            stats.summary()
        },
        flushed,
        stats,
    }
}

type SaveMetadata = fn(&Db, &str, &mut SyncStats) -> Result<(), String>;

fn save_metadata(
    db: &Db,
    stats: &mut SyncStats,
    endpoint: &str,
    result: Download,
    save: SaveMetadata,
) -> Result<(), String> {
    if result.unchanged {
        stats.skipped += 1;
    } else {
        save(db, &result.resp.body, stats)?;
    }
    if let Some(meta) = result.meta {
        db.set_sync_meta(endpoint, &meta).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn sync_feed_and_state(
    client: &mut Client,
    db: &Db,
    role: &str,
    stats: &mut SyncStats,
    on_feed: impl FnOnce(&Db),
) -> Result<usize, String> {
    let secondary: [(&str, SaveMetadata); 3] =
        [("/topics.json", pull_topics), ("/api/feed?f=search", pull_search), ("/people.json", save_people)];
    std::thread::scope(|scope| {
        let jobs = secondary.map(|(path, save)| {
            let mut worker = client.clone();
            let prev = db.sync_meta(path).ok().flatten().unwrap_or_default();
            let job = scope.spawn(move || download(&mut worker, None, path, prev));
            (path, save, job)
        });

        // Persist and publish the primary feed before waiting on optional data.
        let path = "/api/feed?f=items";
        let prev = db.sync_meta(path).ok().flatten().unwrap_or_default();
        let feed = download(client, Some(db), path, prev)?;
        let changed = !feed.unchanged;
        if let Err(err) = save_metadata(db, stats, path, feed, pull_feed) {
            // A bad feed must not hold back the user's own changes.
            let _ = flush_outbox(client, db);
            return Err(err);
        }

        // Begin resolving reading versions as soon as the feed is usable.
        // Never wait on optional topics, search and people before doing so.
        let mut worker = client.clone();
        let home = db.home.clone();
        let catalog = scope.spawn(move || {
            let mut changes = SyncStats::default();
            if let Ok(db) = Db::open(&home) {
                let _ = pull_pub_stats(&mut worker, &db, role, &mut changes);
            }
            changes
        });
        // Also after removals and merges, which add or update nothing.
        if changed {
            on_feed(db);
        }

        let flushed = flush_outbox(client, db).unwrap_or(0);
        let _ = pull_state(client, db);
        if is_admin(role) {
            let _ = pull_creator(client, db);
        }
        for (path, save, job) in jobs {
            if let Ok(Ok(result)) = job.join() {
                let _ = save_metadata(db, stats, path, result, save);
            }
        }
        if let Ok(changes) = catalog.join() {
            stats.added += changes.added;
            stats.updated += changes.updated;
            stats.skipped += changes.skipped;
        }
        Ok(flushed)
    })
}

fn pull_feed(db: &Db, body: &str, stats: &mut SyncStats) -> Result<(), String> {
    let feed = parse_feed(body)?;
    if feed.items.is_empty() {
        return Err("服务器返回的推荐列表是空的".into());
    }
    let delta = db.upsert_feed_incremental(&feed).map_err(|e| e.to_string())?;
    stats.added += delta.added;
    stats.updated += delta.updated;
    stats.skipped += delta.skipped;
    Ok(())
}

fn pull_topics(db: &Db, body: &str, stats: &mut SyncStats) -> Result<(), String> {
    let topics = crate::model::parse_topics_doc(body)?;
    if topics.is_empty() {
        return Ok(());
    }
    let feed = crate::model::ParsedFeed { updated: String::new(), sources: Vec::new(), topics, items: Vec::new() };
    let delta = db.upsert_feed_incremental(&feed).map_err(|e| e.to_string())?;
    stats.added += delta.added;
    stats.updated += delta.updated;
    stats.skipped += delta.skipped;
    Ok(())
}

pub fn pull_creator(client: &mut Client, db: &Db) -> Result<crate::creator::CreatorState, String> {
    let edits = db.creator_edits().map_err(|e| e.to_string())?;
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
    crate::creator::parse_creator_state(&resp.body)?;
    let saved = db.save_creator_snapshot(&resp.body, edits).map_err(|e| e.to_string())?;
    let _ = db.set_meta("creator_forbidden", "0");
    crate::creator::parse_creator_state(&saved)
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
    db.save_creator_edit(&cached.to_string()).map_err(|e| e.to_string())?;
    Ok(state)
}

pub fn pull_people(client: &mut Client, db: &Db) -> Result<(), String> {
    pull_people_stats(client, db, &mut SyncStats::default())
}

fn pull_people_stats(client: &mut Client, db: &Db, stats: &mut SyncStats) -> Result<(), String> {
    let path = "/people.json";
    let prev = db.sync_meta(path).ok().flatten().unwrap_or_default();
    let result = download(client, Some(db), path, prev)?;
    save_metadata(db, stats, path, result, save_people)
}

fn save_people(db: &Db, body: &str, stats: &mut SyncStats) -> Result<(), String> {
    crate::people::parse_people(body)?;
    let prev = db.meta("people_json").ok().flatten().unwrap_or_default();
    if prev == body {
        stats.skipped += 1;
    } else {
        if prev.is_empty() {
            stats.added += 1;
        } else {
            stats.updated += 1;
        }
        db.set_meta("people_json", body).map_err(|e| e.to_string())?;
        db.set_meta("people_cached_at", &now_ms().to_string()).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn pull_search(db: &Db, body: &str, stats: &mut SyncStats) -> Result<(), String> {
    let rows: Vec<_> = parse_search(body)?.into_iter().map(|(id, text)| (id, "检索".to_string(), text)).collect();
    let delta = db.put_documents_delta(&rows).map_err(|e| e.to_string())?;
    stats.added += delta.added;
    stats.updated += delta.updated;
    stats.skipped += delta.skipped;
    Ok(())
}

fn pull_state(client: &mut Client, db: &Db) -> Result<(), String> {
    // Both snapshots must follow the outbox so a pre-upload response cannot
    // overwrite the playback position just accepted by the server.
    std::thread::scope(|scope| {
        let mut worker = client.clone();
        let progress = scope.spawn(move || {
            let resp = worker.get_json("/api/progress").ok()?;
            parse_progress_map(&resp.body).ok()
        });
        let state = client
            .get_json("/api/state?p=todo,read")
            .ok()
            .and_then(|resp| serde_json::from_str::<serde_json::Value>(&resp.body).ok());
        let parts = state.as_ref().and_then(|v| v.get("parts"));
        if let Some(read) = parts.and_then(|v| v.get("read")) {
            reconcile_read(db, &crate::model::read_map_from_value(read))?;
        } else if let Ok(resp) = client.get_json("/api/read") {
            if let Ok(read) = parse_read_map(&resp.body) {
                reconcile_read(db, &read)?;
            }
        }
        if let Some(todo) = parts.and_then(|v| v.get("todo")) {
            reconcile_todos(db, &crate::model::todo_list_from_value(todo))?;
        } else if let Ok(resp) = client.get_json("/api/todo") {
            if let Ok(todo) = parse_todo_list(&resp.body) {
                reconcile_todos(db, &todo)?;
            }
        }
        if let Ok(Some(items)) = progress.join() {
            reconcile_progress(db, &items)?;
        }
        Ok(())
    })
}

fn reconcile_read(db: &Db, server: &HashMap<String, ReadRec>) -> Result<(), String> {
    if server.is_empty() {
        return Ok(());
    }
    let local = db.load_read().map_err(|e| e.to_string())?;
    // replace_read upserts only the supplied rows. Keep newer local records
    // and avoid rewriting the full history on every sync.
    let mut changes = HashMap::new();
    for (id, rec) in server {
        if local.get(id).is_some_and(|prev| prev == rec || prev.at > rec.at) {
            continue;
        }
        changes.insert(id.clone(), rec.clone());
    }
    if !changes.is_empty() {
        db.replace_read(&changes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn reconcile_todos(db: &Db, server: &[TodoItem]) -> Result<(), String> {
    let local = db.load_todos().map_err(|e| e.to_string())?;
    if local.len() == server.len() {
        let by_id: HashMap<_, _> = local.iter().map(|t| (&t.id, t)).collect();
        if server.iter().all(|t| by_id.get(&t.id).copied() == Some(t)) {
            return Ok(());
        }
    }
    // replace_todos checks for pending local edits inside its write transaction.
    db.replace_todos(server).map_err(|e| e.to_string())
}

fn reconcile_progress(db: &Db, server: &HashMap<String, ProgressRec>) -> Result<(), String> {
    if server.is_empty() {
        return Ok(());
    }
    let local = db.load_progress().map_err(|e| e.to_string())?;
    for (id, rec) in server {
        if local.get(id).is_some_and(|prev| prev == rec || prev.dirty || prev.updated_at > rec.updated_at) {
            continue;
        }
        db.apply_progress_server(id, rec).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn flush_outbox(client: &mut Client, db: &Db) -> Result<usize, String> {
    let rows = db.outbox().map_err(|e| e.to_string())?;
    // Try every queue, so one the server rejects cannot hold back the others.
    let results =
        [flush_reads(client, db, &rows), flush_progress(client, db, &rows), flush_todos(client, db, &rows)];
    results.into_iter().sum()
}

fn check_write_response(resp: &RawResp, kind: &str) -> Result<(), String> {
    if !(200..300).contains(&resp.status) {
        return Err(format!("提交{kind}失败（{}）", resp.status));
    }
    if !resp.body.trim().is_empty() {
        let value: serde_json::Value = serde_json::from_str(&resp.body).map_err(|_| format!("无法确认{kind}已保存"))?;
        if value.get("ok").and_then(|v| v.as_bool()) == Some(false) {
            return Err(format!("服务器未保存{kind}"));
        }
    }
    Ok(())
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
    for (chunk, seqs) in ops.chunks(READ_BATCH).zip(send_seq.chunks(READ_BATCH)) {
        let body = serde_json::json!({ "ops": chunk.iter().map(|op| serde_json::json!({
            "id": op.id, "read": op.read, "at": op.at, "how": op.how
        })).collect::<Vec<_>>() });
        let resp = client.call("POST", "/api/read", Some(body.to_string().as_bytes())).map_err(|e| e.to_string())?;
        check_write_response(&resp, "已读状态")?;
        db.ack(seqs).map_err(|e| e.to_string())?;
        latest = parse_read_map(&resp.body).unwrap_or(latest);
    }
    reconcile_read(db, &latest)?;
    Ok(drop_seq.len() + send_seq.len())
}

fn flush_progress(client: &mut Client, db: &Db, rows: &[OutboxRow]) -> Result<usize, String> {
    // Several local seeks for one video supersede each other; send its last
    // position once. Acknowledge only the sequences from this outbox snapshot.
    let mut pending: HashMap<&str, Vec<i64>> = HashMap::new();
    for row in rows.iter().filter(|row| row.kind == "progress") {
        pending.entry(&row.entity).or_default().push(row.seq);
    }
    let mut n = 0;
    for row in rows.iter().filter(|row| row.kind == "progress") {
        let seqs = &pending[row.entity.as_str()];
        if seqs.last() != Some(&row.seq) {
            continue;
        }
        let resp = client.call("POST", "/api/progress", Some(row.payload.as_bytes())).map_err(|e| e.to_string())?;
        if resp.status >= 400 {
            return Err(format!("提交阅读进度失败（{}）", resp.status));
        }
        let value: serde_json::Value = serde_json::from_str(&resp.body).map_err(|e| e.to_string())?;
        if value.get("ok").and_then(|v| v.as_bool()) == Some(false) {
            return Err("服务器未保存播放进度".into());
        }
        // A legacy success response may omit the saved item. Keep the posted
        // position until the following GET provides the server timestamp.
        let posted;
        let item = if let Some(item) = value.get("item") {
            item
        } else {
            posted = serde_json::from_str(&row.payload).map_err(|e| e.to_string())?;
            &posted
        };
        let rec = ProgressRec {
            t: item.get("t").and_then(|x| x.as_i64()).ok_or("播放进度响应缺少位置")?,
            d: item.get("d").and_then(|x| x.as_i64()).unwrap_or(0),
            updated_at: item.get("updatedAt").and_then(|x| x.as_i64()).unwrap_or(0),
            dirty: false,
        };
        db.ack_progress(&row.entity, seqs, &rec).map_err(|e| e.to_string())?;
        n += seqs.len();
    }
    Ok(n)
}

fn flush_todos(client: &mut Client, db: &Db, rows: &[OutboxRow]) -> Result<usize, String> {
    let todo_rows: Vec<&OutboxRow> = rows.iter().filter(|r| r.kind == "todo").collect();
    if todo_rows.is_empty() {
        return Ok(0);
    }
    let mut latest = None;
    for rows in todo_rows.chunks(TODO_BATCH) {
        let mut ops = Vec::with_capacity(rows.len());
        let mut seqs = Vec::with_capacity(rows.len());
        for row in rows {
            let v =
                serde_json::from_str::<serde_json::Value>(&row.payload).map_err(|_| "待办记录格式错误".to_owned())?;
            if parse_todo_op(&v).is_none() {
                return Err("无法识别本地待办操作".into());
            }
            ops.push(v);
            seqs.push(row.seq);
        }
        let body = serde_json::json!({ "ops": ops });
        let resp = client.call("POST", "/api/todo", Some(body.to_string().as_bytes())).map_err(|e| e.to_string())?;
        check_write_response(&resp, "待办")?;
        // A later batch can fail. Never replay already accepted operations.
        db.ack(&seqs).map_err(|e| e.to_string())?;
        latest = Some(resp.body);
    }
    // The POST already carries the resulting list. Older servers without
    // this field are reconciled by the subsequent combined state request.
    if let Some(body) = latest {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&body) {
            if let Some(items) = v.get("items") {
                reconcile_todos(db, &crate::model::todo_list_from_value(items))?;
            }
        }
    }
    Ok(todo_rows.len())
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
    let _ = crate::paths::write_atomic(&dir.join(name), bytes);
}

fn cache_read(db: &Db, name: &str) -> Option<Vec<u8>> {
    crate::paths::read_whole(&reader_cache_dir(db).join(name)).ok()
}

mod loading;
#[cfg(test)]
mod loading_tests;
#[cfg(test)]
mod recovery_tests;
use loading::ReaderBatch;
pub(crate) use loading::warm_articles;

pub fn pull_pub(client: &mut Client, db: &Db, role: &str) -> Result<crate::reader::PubIndex, String> {
    pull_pub_stats(client, db, role, &mut SyncStats::default()).map(std::sync::Arc::unwrap_or_clone)
}

fn pull_pub_stats(
    client: &mut Client,
    db: &Db,
    role: &str,
    stats: &mut SyncStats,
) -> Result<std::sync::Arc<crate::reader::PubIndex>, String> {
    loading::catalog(client, db, role, stats, true)
}

fn reader_key(client: &mut Client, db: &Db, force: bool, scope: &str) -> Result<String, String> {
    let lock = loading::resource_lock(db, "reader-key");
    let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    if let Ok(Some(cached)) = db.meta("reader_key") {
        if !cached.is_empty() {
            return Ok(cached);
        }
    }
    loading::with_retry_delay(db, scope, "reader-key", force, || {
        download_reader_key(client, db)
    })
}

fn download_reader_key(client: &mut Client, db: &Db) -> Result<String, String> {
    let resp = get_renewing(client, db, "/api/auth?op=readerkey")?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("无法读取阅读密钥（{}）", resp.status));
    }
    let key = crate::reader::parse_readerkey(&resp.body).ok_or_else(|| "阅读密钥为空".to_string())?;
    let _ = db.set_meta("reader_key", &key);
    Ok(key)
}

fn shard_contains(data: &serde_json::Value, id: &str, item: &crate::reader::PubItem) -> bool {
    // Gated shards are keyed by article. An unkeyed body is meaningful only
    // on the per-article endpoint and must never be shared between rows.
    if data.get(id).is_none() {
        return false;
    }
    let (full, web) = crate::reader::gated_docs(data, id);
    (full.is_some() || web.is_some())
        && item.tabs.iter().all(|tab| match crate::model::canon_tab(tab).as_str() {
            "full" => full.is_some(),
            "web" => web.is_some() || item.web_fail.is_some(),
            _ => true,
        })
}

fn load_gated_shard(
    client: &mut Client,
    db: &Db,
    shard: i64,
    id: &str,
    item: &crate::reader::PubItem,
    force: bool,
    retry_scope: &str,
) -> Result<Option<serde_json::Value>, String> {
    let plain_name = format!("g{shard}.json");
    let bin_name = format!("g{shard}.bin");
    let valid = |bytes: &[u8]| serde_json::from_slice(bytes).ok().filter(|v| shard_contains(v, id, item));
    let cached = |client: &mut Client| {
        if let Some(data) = cache_read(db, &plain_name).and_then(|bytes| valid(&bytes)) {
            return Some(data);
        }
        let bytes = cache_read(db, &bin_name)?;
        let key = reader_key(client, db, false, retry_scope).ok()?;
        let plain = crate::reader::decrypt_shard(&bytes, &key).ok()?;
        let data = valid(&plain)?;
        cache_write(db, &plain_name, &plain);
        Some(data)
    };
    let fetch = |client: &mut Client| {
        let key = reader_key(client, db, force, retry_scope)?;
        loading::with_retry_delay(db, retry_scope, &format!("shard:{shard}"), force, || {
            let asked_at = now_ms();
            let path = format!("/read/g{shard}.bin");
            let resp = get_renewing(client, db, &path)?;
            if !(200..300).contains(&resp.status) {
                return Err(format!("无法下载全文分片（{}）", resp.status));
            }
            let plain = crate::reader::decrypt_shard(&resp.bytes, &key).or_else(|err| {
                // The server may have rotated the key. Keep the old one unless the
                // server supplies a different key.
                match download_reader_key(client, db) {
                    Ok(next) if next != key => crate::reader::decrypt_shard(&resp.bytes, &next),
                    _ => Err(err),
                }
            })?;
            let data: serde_json::Value = serde_json::from_slice(&plain).map_err(|e| e.to_string())?;
            if !shard_contains(&data, id, item) {
                // The published shard can lag the catalog. Keep the previous good
                // files and let the caller try the per-article endpoint once.
                return Ok(None);
            }
            cache_write(db, &bin_name, &resp.bytes);
            cache_write(db, &plain_name, &plain);
            let _ = db.set_meta(&format!("shard_at:{shard}"), &asked_at.to_string());
            Ok(Some(data))
        })
    };
    if force {
        return fetch(client);
    }
    if !loading::shard_outdated(db, shard) || loading::shard_lags(db, retry_scope, shard) {
        return cached(client).map_or_else(|| fetch(client), |data| Ok(Some(data)));
    }
    // An older copy is still better than nothing when the new one is unavailable.
    let fresh = fetch(client);
    if matches!(fresh, Ok(None)) {
        loading::note_shard_lag(db, retry_scope, shard);
    }
    match fresh {
        Ok(Some(data)) => Ok(Some(data)),
        other => cached(client).map_or(other, |data| Ok(Some(data))),
    }
}

fn reader_role(client: &mut Client, db: &Db, force: bool) -> String {
    let lock = loading::resource_lock(db, "reader-role");
    let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    let role = db.meta("role").ok().flatten().unwrap_or_default();
    if !role.is_empty() {
        return role;
    }
    let scope = loading::catalog_scope(client, db, "");
    loading::with_retry_delay(db, &scope, "reader-role", force, || {
        let account = me(client).map_err(|e| e.to_string())?.ok_or("未能读取账号角色")?;
        let _ = db.set_meta("role", &account.role);
        Ok(account.role)
    })
    .unwrap_or_default()
}

pub fn refresh_reader_catalog(client: &mut Client, db: &Db) -> Result<(), String> {
    for endpoint in ["/read/pub.json", "/api/fulltext?f=pub"] {
        let _ = db.clear_sync_meta(endpoint);
    }
    let _ = db.set_meta("reader_key", "");
    let role = reader_role(client, db, true);
    pull_pub_stats(client, db, &role, &mut SyncStats::default())?;
    if is_admin(&role) {
        let scope = loading::catalog_scope(client, db, &role);
        let _ = reader_key(client, db, true, &scope)?;
    }
    Ok(())
}

pub(crate) fn open_article(
    client: &mut Client,
    db: &Db,
    id: &str,
    image_max: u64,
    ready: impl FnMut(&loading::Documents),
) -> Result<(), String> {
    ReaderBatch::new(client, db, false).with_source_fallback().fetch(client, db, id, image_max, false, ready)
}

pub fn fetch_article(client: &mut Client, db: &Db, id: &str, image_max: u64) -> Result<(), String> {
    open_article(client, db, id, image_max, |_| {})
}

pub fn refresh_article(client: &mut Client, db: &Db, id: &str, image_max: u64) -> Result<(), String> {
    ReaderBatch::new(client, db, true).with_source_fallback().fetch(client, db, id, image_max, true, |_| {})
}

mod images;
use images::cache_images_parallel;
pub use images::{cache_posters, fetch_image};
pub(crate) use images::{reader_images, warm_poster_urls};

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
    precache_until(client, db, prefer, limit, image_max, |done, total, id| {
        on_progress(done, total, id);
        true
    })
}

/// Return false from the callback to stop before starting the next article.
pub(crate) fn precache_until(
    client: &mut Client,
    db: &Db,
    prefer: &[String],
    limit: usize,
    image_max: u64,
    mut keep_going: impl FnMut(usize, usize, &str) -> bool,
) -> Result<usize, String> {
    let ids = db.reading_queue(prefer, limit).map_err(|e| e.to_string())?;
    let total = ids.len();
    let mut done = 0;
    let mut batch = None;
    for id in ids {
        if !keep_going(done, total, &id) {
            return Ok(done);
        }
        let batch = batch.get_or_insert_with(|| ReaderBatch::new(client, db, false));
        if batch.fetch(client, db, &id, image_max, false, |_| {}).is_ok() {
            done += 1;
        }
    }
    if !keep_going(done, total, "") {
        return Ok(done);
    }
    let _ = db.set_meta("precache_done", &done.to_string());
    let _ = db.set_meta("precache_status", &format!("已按阅读顺序缓存 {done}/{total} 篇"));
    Ok(done)
}

pub fn fetch_external_article(client: &mut Client, db: &Db, id: &str, url: &str, image_max: u64) -> Result<(), String> {
    if db.document(id, "web").ok().flatten().is_some_and(|body| !body.trim().is_empty()) {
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
    let mut batch = ReaderBatch::new(client, db, false);
    for id in &ids {
        let had_sum = db.document(id, "sum").ok().flatten().is_some();
        if batch.fetch(client, db, id, image_max, false, |_| {}).is_ok() {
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
    let _ = db.set_meta("precache_status", &format!("已预缓存 {done} 篇摘要/全文、封面，以及观点 people.json"));
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::mock::{spawn, HttpResp};
    use crate::api::CookieJar;
    use crate::model::{parse_feed, TodoDraft, TodoOp};
    use std::sync::{Arc, Mutex};

    pub(super) fn tmp() -> std::path::PathBuf {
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
    fn pending_login_is_rejected_with_and_without_an_inline_account() {
        for inline in [true, false] {
            let server = spawn(move |req| {
                let body = if !inline && req.path == "/api/auth?op=login" {
                    r#"{"ok":true}"#
                } else {
                    r#"{"user":{"username":"reader","status":"pending"}}"#
                };
                let mut response = HttpResp::json(200, body);
                response.headers.push(("set-cookie".into(), "session=pending; Path=/".into()));
                response
            });
            let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
            let reason = login(&mut client, "reader", "test").unwrap_err();
            assert!(reason.contains("等待审批"));
            assert!(client.jar.is_empty());
        }
    }

    #[test]
    fn inactive_session_stops_before_sync_and_clears_cookies() {
        for (code, body) in [
            (200, r#"{"user":{"username":"reader","status":"pending"}}"#),
            (200, r#"{"user":{"username":"reader","status":"suspended"}}"#),
            (403, r#"{"error":"forbidden"}"#),
        ] {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let log = seen.clone();
            let server = spawn(move |req| {
                log.lock().unwrap().push(req.path.clone());
                HttpResp::json(code, body)
            });
            let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
            client.jar.ingest("session=prior; Path=/", "127.0.0.1", false);
            let db = Db::open(&tmp()).unwrap();
            let out = sync_all(&mut client, &db, 0, 0, false);
            assert!(out.online && out.unauthorized && out.account.is_none());
            assert!(client.jar.is_empty());
            assert_eq!(seen.lock().unwrap().as_slice(), ["/api/auth?op=me"]);
        }
    }

    #[test]
    fn legacy_accounts_and_transient_failures_preserve_sessions() {
        let server = spawn(|req| {
            if req.path == "/api/auth?op=login" {
                let mut response = HttpResp::json(200, r#"{"user":{"username":"reader"}}"#);
                response.headers.push(("set-cookie".into(), "session=active; Path=/".into()));
                response
            } else {
                HttpResp::json(503, "{}")
            }
        });
        let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
        assert_eq!(login(&mut client, "reader", "test").unwrap().username, "reader");
        let db = Db::open(&tmp()).unwrap();
        let out = sync_all(&mut client, &db, 0, 0, false);
        assert!(!out.online && !out.unauthorized);
        assert!(!client.jar.is_empty());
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
    fn sync_emits_the_changed_feed_early_and_requests_each_resource_once() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        let server = spawn(move |req| {
            seen.lock().unwrap().push((req.path.clone(), req.headers.contains_key("if-none-match")));
            let body = match req.path.as_str() {
                "/api/auth?op=me" => return HttpResp::json(200, r#"{"user":{"username":"reader","role":"member"}}"#),
                "/api/feed?f=items" => include_str!("../fixtures/sample_items.json"),
                "/api/feed?f=search" => r#"{"items":{"ab32ee925d":"补充文本"}}"#,
                "/people.json" => r#"{"topics":[],"people":[{"id":"demo"}],"items":[]}"#,
                "/topics.json" => "[]",
                "/api/fulltext?f=pub" => r#"{"items":{},"imgs":{}}"#,
                "/api/state?p=todo,read" => {
                    return HttpResp::json(200, r#"{"parts":{"read":{"items":{}},"todo":{"items":[]}}}"#)
                }
                "/api/progress" => return HttpResp::json(200, r#"{"items":{}}"#),
                _ => return HttpResp::json(404, "{}"),
            };
            if req.headers.contains_key("if-none-match") {
                return HttpResp::json(304, "");
            }
            let mut response = HttpResp::json(200, body);
            response.headers.push(("etag".into(), r#""first""#.into()));
            response
        });
        let home = tmp();
        let db = Db::open(&home).unwrap();
        let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
        let mut callbacks = 0;
        for round in 0..2 {
            let result = sync_all_with_feed(&mut client, &db, 0, 1_000_000, false, |db| {
                callbacks += 1;
                assert_eq!(db.load_feed_cards().unwrap().len(), 3);
                assert!(db.meta("people_json").unwrap().is_none());
                assert!(db.document("ab32ee925d", "检索").unwrap().is_none());
            });
            assert!(result.online, "{}", result.message);
            assert!(db.meta("people_json").unwrap().is_some());
            assert_eq!(db.search_ids("补充文本").unwrap(), ["ab32ee925d"]);
            let requests = std::mem::take(&mut *log.lock().unwrap());
            assert_eq!(requests.iter().filter(|(_, conditional)| *conditional).count(), round * 5);
            let mut paths: Vec<_> = requests.into_iter().map(|(path, _)| path).collect();
            paths.sort();
            assert_eq!(
                paths,
                [
                    "/api/auth?op=me",
                    "/api/feed?f=items",
                    "/api/feed?f=search",
                    "/api/fulltext?f=pub",
                    "/api/progress",
                    "/api/state?p=todo,read",
                    "/people.json",
                    "/topics.json",
                ]
            );
        }
        assert_eq!(callbacks, 1);
        drop(db);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn failed_feed_discards_optional_responses_before_a_different_session() {
        let server = spawn(|req| match req.path.as_str() {
            "/api/auth?op=me" => HttpResp::json(200, r#"{"user":{"username":"first"}}"#),
            "/people.json" => {
                let first = req.headers.get("cookie").is_some_and(|c| c == "session=one");
                let id = if first { "old" } else { "current" };
                let body = serde_json::json!({"people":[{"id":id}]});
                HttpResp::json(200, &body.to_string())
            }
            _ => HttpResp::json(503, "{}"),
        });
        let home = tmp();
        let db = Db::open(&home).unwrap();
        let mut first = Client::new(&server.url, CookieJar::default()).unwrap();
        first.jar.ingest("session=one; Path=/", "127.0.0.1", false);
        assert!(!sync_all(&mut first, &db, 0, 0, false).online);
        assert!(db.meta("people_json").unwrap().is_none());
        let mut next = Client::new(&server.url, CookieJar::default()).unwrap();
        next.jar.ingest("session=two; Path=/", "127.0.0.1", false);
        pull_people(&mut next, &db).unwrap();
        let raw = db.meta("people_json").unwrap().unwrap();
        assert_eq!(crate::people::parse_people(&raw).unwrap().people[0].id, "current");
        drop(db);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn progress_sync_coalesces_seeks_and_preserves_newer_pending_edits() {
        let home = tmp();
        let db = Db::open(&home).unwrap();
        let feed = parse_feed(r#"{"items":[{"id":"videocard","play":{"id":"video1"}}]}"#).unwrap();
        db.replace_feed(&feed).unwrap();
        db.set_video_progress("video1", 1, 90).unwrap();
        db.set_video_progress("video1", 12, 90).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        let path = home.clone();
        let server = spawn(move |req| match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/api/auth?op=me") => HttpResp::json(200, r#"{"user":{"username":"reader"}}"#),
            ("GET", "/api/feed?f=items") => {
                HttpResp::json(200, r#"{"items":[{"id":"videocard","play":{"id":"video1"}}]}"#)
            }
            ("GET", "/api/state?p=todo,read") => {
                HttpResp::json(200, r#"{"parts":{"read":{"items":{}},"todo":{"items":[]}}}"#)
            }
            ("POST", "/api/progress") => {
                let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
                seen.lock().unwrap().push(format!("POST {}", body["t"]));
                Db::open(&path).unwrap().set_video_progress("video1", 45, 90).unwrap();
                HttpResp::json(200, r#"{"item":{"t":12,"d":90,"updatedAt":9}}"#)
            }
            ("GET", "/api/progress") => {
                seen.lock().unwrap().push("GET".into());
                HttpResp::json(200, r#"{"items":{"video1":{"t":12,"d":90,"updatedAt":9}}}"#)
            }
            _ => HttpResp::json(404, "{}"),
        });
        let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
        let result = sync_all(&mut client, &db, 0, 0, false);
        assert_eq!(result.flushed, 2);
        assert_eq!(log.lock().unwrap().as_slice(), ["POST 12", "GET"]);
        let progress = db.load_progress().unwrap();
        assert_eq!(progress["video1"].t, 45);
        assert!(progress["video1"].dirty);
        assert_eq!(db.outbox().unwrap().len(), 1);
        drop(db);
        let _ = std::fs::remove_dir_all(home);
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
            &save_idea_body(None, &["e8facf02c1".into()], std::slice::from_ref(&snap), "", "从一个数字讲起", "反差", "item:e8facf02c1", &["Letterboxd".into()], "纸面志"),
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
