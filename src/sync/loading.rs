//! The catalog is refreshed by sync, not by every article open. The foreground
//! reader and the background queue share the same immutable catalog and disk cache.
use super::*;
use crate::reader::{PubIndex, PubItem};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

type LockTable = Mutex<HashMap<(std::path::PathBuf, String), Weak<Mutex<()>>>>;

// Serialize only loads for the same resource. Re-check the cache under the
// resource lock so a foreground open can join an in-flight prefetch.
pub(super) fn resource_lock(db: &Db, name: &str) -> Arc<Mutex<()>> {
    static LOADS: OnceLock<LockTable> = OnceLock::new();
    let mut table = LOADS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let key = (db.home.clone(), name.to_owned());
    if let Some(lock) = table.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    table.retain(|_, v| v.strong_count() > 0);
    let lock = Arc::new(Mutex::new(()));
    table.insert(key, Arc::downgrade(&lock));
    lock
}

// A foreground open often follows a prefetch immediately. Cache misses and
// network failures have no SQLite result for the next caller to reuse. Keep a
// brief, bounded retry delay, bypassed by an explicit sync or a new revision.
struct FailedLoad {
    home: std::path::PathBuf,
    scope: String,
    name: String,
    until: Instant,
    error: String,
}

static FAILED: Mutex<VecDeque<FailedLoad>> = Mutex::new(VecDeque::new());

fn recent_failure(db: &Db, scope: &str, name: &str, forget: bool) -> Option<String> {
    let mut failed = FAILED.lock().unwrap_or_else(|p| p.into_inner());
    let now = Instant::now();
    let matches = |f: &FailedLoad| f.home == db.home && f.scope == scope && f.name == name;
    failed.retain(|f| f.until > now && !(forget && matches(f)));
    failed.iter().find(|f| matches(f)).map(|f| f.error.clone())
}

fn delay_retry(db: &Db, scope: &str, name: &str, delay: Duration, error: &str) {
    let mut failed = FAILED.lock().unwrap_or_else(|p| p.into_inner());
    failed.push_front(FailedLoad {
        home: db.home.clone(),
        scope: scope.into(),
        name: name.into(),
        until: Instant::now() + delay,
        error: error.into(),
    });
    failed.truncate(2048);
}

pub(super) fn with_retry_delay<T>(
    db: &Db,
    scope: &str,
    name: &str,
    force: bool,
    load: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if let Some(error) = recent_failure(db, scope, name, force) {
        return Err(error);
    }
    let result = load();
    if let Err(error) = &result {
        delay_retry(db, scope, name, Duration::from_secs(10), error);
    }
    result
}

// The server answered but does not have an advertised version yet. Asking on
// every open cannot help before the next publish, which changes the revision.
const LACKING_DELAY: Duration = Duration::from_secs(10 * 60);

/// The catalog was republished after this shard was downloaded.
pub(super) fn shard_outdated(db: &Db, shard: i64) -> bool {
    let at = |key: &str| db.meta(key).ok().flatten().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    at(&format!("shard_at:{shard}")) < at("catalog_changed_at")
}

pub(super) fn shard_lags(db: &Db, scope: &str, shard: i64) -> bool {
    recent_failure(db, scope, &format!("lag:{shard}"), false).is_some()
}

pub(super) fn note_shard_lag(db: &Db, scope: &str, shard: i64) {
    delay_retry(db, scope, &format!("lag:{shard}"), LACKING_DELAY, "");
}

struct CachedCatalog {
    home: std::path::PathBuf,
    scope: String,
    revision: String,
    index: Arc<PubIndex>,
}

// Keep at most one parsed catalog in memory. Scope by library, server, user,
// role and the revision committed in SQLite, even when using a custom server.
static CATALOG: Mutex<Option<CachedCatalog>> = Mutex::new(None);

pub(super) fn catalog_scope(client: &Client, db: &Db, role: &str) -> String {
    let user = db.meta("username").ok().flatten().unwrap_or_default();
    format!("{}\n{user}\n{role}", client.base)
}

fn read_cached(db: &Db, scope: &str) -> Option<Arc<PubIndex>> {
    if db.meta("catalog_scope").ok()?? != scope {
        return None;
    }
    let revision = db.meta("catalog_revision").ok()??;
    if let Some(c) = CATALOG.lock().ok()?.as_ref() {
        if c.home == db.home && c.scope == scope && c.revision == revision {
            return Some(c.index.clone());
        }
    }
    let bytes = cache_read(db, "pub.json")?;
    if body_hash(&bytes) != revision {
        return None;
    }
    let index = Arc::new(crate::reader::parse_pub(std::str::from_utf8(&bytes).ok()?).ok()?);
    *CATALOG.lock().ok()? = Some(CachedCatalog {
        home: db.home.clone(),
        scope: scope.into(),
        revision,
        index: index.clone(),
    });
    Some(index)
}

pub(super) fn catalog(
    client: &mut Client,
    db: &Db,
    role: &str,
    stats: &mut SyncStats,
    refresh: bool,
) -> Result<Arc<PubIndex>, String> {
    let scope = catalog_scope(client, db, role);
    // A cached open need not wait for an unrelated online revalidation.
    if !refresh {
        if let Some(index) = read_cached(db, &scope) {
            return Ok(index);
        }
    }
    let lock = resource_lock(db, "catalog");
    let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
    let cached = read_cached(db, &scope);
    if !refresh {
        if let Some(index) = cached {
            return Ok(index);
        }
    }
    with_retry_delay(db, &scope, "catalog", refresh, || {
        download_catalog(client, db, role, stats, &scope, cached)
    })
}

fn download_catalog(
    client: &mut Client,
    db: &Db,
    role: &str,
    stats: &mut SyncStats,
    scope: &str,
    cached: Option<Arc<PubIndex>>,
) -> Result<Arc<PubIndex>, String> {
    let mut paths = ["/api/fulltext?f=pub", "/read/pub.json"];
    if is_admin(role) {
        paths.reverse();
    }
    let mut last_err = "无法读取阅读目录".to_owned();
    for path in paths {
        // A validator from another endpoint/account cannot validate this file.
        let valid =
            cached.is_some() && db.meta("catalog_path").ok().flatten().as_deref() == Some(path);
        let prev = if valid {
            db.sync_meta(path).ok().flatten().unwrap_or_default()
        } else {
            SyncMeta::default()
        };
        let Download {
            resp,
            unchanged,
            meta,
        } = match download(client, Some(db), path, prev) {
            Ok(result) => result,
            Err(err) => {
                last_err = err;
                continue;
            }
        };
        if unchanged {
            if let Some(index) = cached.as_ref().filter(|_| valid) {
                if let Some(ref meta) = meta {
                    let _ = db.set_sync_meta(path, meta);
                }
                stats.skipped += 1;
                return Ok(index.clone());
            }
        }
        if !(200..300).contains(&resp.status) {
            last_err = format!("阅读目录返回 {}", resp.status);
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&resp.body) else {
            last_err = "阅读目录格式无效".into();
            continue;
        };
        if !v.get("items").is_some_and(|x| x.is_object()) {
            last_err = "阅读目录缺少条目".into();
            continue;
        }
        let index = Arc::new(crate::reader::parse_pub_value(&v)?);
        db.put_image_indexes(&index.imgs)
            .map_err(|e| e.to_string())?;
        let mut rows = Vec::new();
        for (id, item) in &index.items {
            if let Some(sum) = &item.sum {
                rows.push((id.clone(), "sum".into(), sum.html.clone()));
            }
            if let Some((reason, excerpt)) = &item.web_fail {
                let note = format!(
                    "<p>没能提取出阅读模式（{reason}）</p><p>{}</p>",
                    excerpt.replace('<', "&lt;")
                );
                rows.push((id.clone(), "webFail".into(), note));
            }
        }
        let delta = db.put_documents_delta(&rows).map_err(|e| e.to_string())?;
        stats.skipped += delta.skipped;
        stats.added += delta.added;
        stats.updated += delta.updated;
        cache_write(db, "pub.json", &resp.bytes);
        let meta = meta.ok_or("阅读目录缺少版本")?;
        let revision = meta.body_hash.clone();
        if db.meta("catalog_revision").ok().flatten().as_ref() != Some(&revision) {
            db.set_meta("catalog_changed_at", &now_ms().to_string())
                .map_err(|e| e.to_string())?;
        }
        db.set_meta("catalog_scope", scope)
            .map_err(|e| e.to_string())?;
        db.set_meta("catalog_path", path)
            .map_err(|e| e.to_string())?;
        db.set_meta("catalog_revision", &revision)
            .map_err(|e| e.to_string())?;
        db.set_sync_meta(path, &meta).map_err(|e| e.to_string())?;
        *CATALOG.lock().unwrap_or_else(|p| p.into_inner()) = Some(CachedCatalog {
            home: db.home.clone(),
            scope: scope.into(),
            revision,
            index: index.clone(),
        });
        return Ok(index);
    }
    cached.ok_or(last_err)
}

pub(super) struct ReaderBatch {
    role: String,
    retry_scope: String,
    allow_source: bool,
    index: Option<Arc<PubIndex>>,
    // Shards often contain consecutive articles. Bound the extra memory to one.
    shard: Option<(i64, serde_json::Value)>,
}

pub(super) type Documents = HashMap<(String, String), String>;

fn has(docs: &Documents, key: &str) -> bool {
    docs.iter()
        .any(|((_, tab), body)| tab == key && !body.trim().is_empty())
}

fn needs_body(item: Option<&PubItem>, docs: &Documents) -> bool {
    let Some(item) = item else {
        return !has(docs, "full") && !has(docs, "web");
    };
    if item.tabs.is_empty() {
        return !has(docs, "full") && !has(docs, "web") && (item.g.is_some() || !has(docs, "sum"));
    }
    item.tabs.iter().any(|tab| {
        let tab = crate::model::canon_tab(tab);
        matches!(tab.as_str(), "sum" | "full" | "web")
            && !(tab == "web" && item.web_fail.is_some())
            && !has(docs, &tab)
    })
}

fn retry_scope(client: &Client, db: &Db, role: &str) -> String {
    let revision = db.meta("catalog_revision").ok().flatten().unwrap_or_default();
    format!("{}\n{revision}", catalog_scope(client, db, role))
}

impl ReaderBatch {
    pub(super) fn new(client: &mut Client, db: &Db, force: bool) -> Self {
        let role = reader_role(client, db, force);
        let index = catalog(client, db, &role, &mut SyncStats::default(), force).ok();
        let retry_scope = retry_scope(client, db, &role);
        Self {
            role,
            retry_scope,
            allow_source: false,
            index,
            shard: None,
        }
    }

    // Only a deliberate open or refresh may contact the original publisher.
    pub(super) fn with_source_fallback(mut self) -> Self {
        self.allow_source = true;
        self
    }

    fn load_body(
        &mut self,
        client: &mut Client,
        db: &Db,
        id: &str,
        force: bool,
    ) -> Result<(), String> {
        if let Some(item) = self.index.as_ref().and_then(|p| p.items.get(id)) {
            if let Some(shard) = item.g.filter(|_| is_admin(&self.role)) {
                let cached = self
                    .shard
                    .as_ref()
                    .is_some_and(|(n, data)| *n == shard && shard_contains(data, id, item));
                if force || !cached {
                    let name = format!("shard:{shard}");
                    let lock = resource_lock(db, &name);
                    let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
                    self.shard =
                        load_gated_shard(client, db, shard, id, item, force, &self.retry_scope)?
                            .map(|data| (shard, data));
                }
                if let Some((_, gated)) = &self.shard {
                    let (full, web) = crate::reader::gated_docs(gated, id);
                    let rows: Vec<_> = [("full", full), ("web", web)]
                        .into_iter()
                        .filter_map(|(k, doc)| doc.map(|d| (id.to_owned(), k.into(), d.html)))
                        .collect();
                    db.put_documents(&rows).map_err(|e| e.to_string())?;
                    if !shard_outdated(db, shard) {
                        db.confirm_bodies(id).map_err(|e| e.to_string())?;
                    }
                    return Ok(());
                }
            }
        }
        // This endpoint accepts legacy Chinese tab names as well as full/web.
        // Never retry it a second time just because there is no reader version.
        let path = format!(
            "/api/fulltext?id={}",
            url::form_urlencoded::byte_serialize(id.as_bytes()).collect::<String>()
        );
        let resp = get_renewing(client, db, &path)?;
        if !(200..300).contains(&resp.status) {
            return Err(format!("正文返回 {}", resp.status));
        }
        let v: serde_json::Value = serde_json::from_str(&resp.body).map_err(|e| e.to_string())?;
        if crate::reader::looks_like_pub(&v) {
            let sum = v
                .get("items")
                .and_then(|items| items.get(id))
                .and_then(|it| it.get("sum"))
                .and_then(crate::model::parse_reader_doc)
                .ok_or("阅读目录缺少这篇文章")?;
            db.put_document(id, "sum", &sum.html)
                .map_err(|e| e.to_string())?;
        } else {
            let rows: Vec<_> = crate::model::tabs_from_value(&v)
                .into_iter()
                .map(|(tab, body)| (id.to_owned(), tab, body))
                .collect();
            if rows.is_empty() {
                return Err("正文响应为空".into());
            }
            db.put_documents(&rows).map_err(|e| e.to_string())?;
            db.confirm_bodies(id).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(super) fn fetch(
        &mut self,
        client: &mut Client,
        db: &Db,
        id: &str,
        image_max: u64,
        force: bool,
        mut ready: impl FnMut(&Documents),
    ) -> Result<(), String> {
        let lock = resource_lock(db, &format!("article:{id}"));
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        let load = || db.load_documents_for(id).map_err(|e| e.to_string());
        let mut docs = load()?;
        // The feed can list an article before the cached catalog knows it.
        // Only an open waits for this, and only once per catalog revision.
        let known = |batch: &Self| batch.index.as_ref().is_some_and(|p| p.items.contains_key(id));
        let missing = format!("catalog:{id}");
        if self.allow_source
            && !force
            && self.index.is_some()
            && !known(self)
            && recent_failure(db, &self.retry_scope, &missing, false).is_none()
        {
            if let Ok(index) = catalog(client, db, &self.role, &mut SyncStats::default(), true) {
                self.index = Some(index);
                self.retry_scope = retry_scope(client, db, &self.role);
            }
            if !known(self) {
                delay_retry(db, &self.retry_scope, &missing, LACKING_DELAY, "");
            }
        }
        let entry = self.index.as_ref().and_then(|p| p.items.get(id));
        if !has(&docs, "sum") {
            if let Some(sum) = entry.and_then(|it| it.sum.as_ref()) {
                db.put_document(id, "sum", &sum.html)
                    .map_err(|e| e.to_string())?;
                docs.insert((id.to_owned(), "sum".into()), sum.html.clone());
            }
        }
        let readable = |docs: &Documents| ["sum", "full", "web"].iter().any(|tab| has(docs, tab));
        let mut result = Ok(());
        let scope = self.retry_scope.clone();
        let lacking = format!("lacking:{id}");
        let wanted = !readable(&docs)
            || needs_body(entry, &docs) && recent_failure(db, &scope, &lacking, false).is_none();
        if force || wanted {
            result = with_retry_delay(db, &scope, &format!("article:{id}"), force, || {
                self.load_body(client, db, id, force)?;
                docs = load()?;
                if !readable(&docs) {
                    return Err("没有可缓存的阅读版".into());
                }
                if needs_body(self.index.as_ref().and_then(|p| p.items.get(id)), &docs) {
                    delay_retry(db, &scope, &lacking, LACKING_DELAY, "");
                }
                Ok(())
            });
        }
        if self.allow_source && !readable(&docs) {
            if let Some(url) = db
                .article_url(id)
                .ok()
                .flatten()
                .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
            {
                // A failed prefetch may suppress the API call above. The source
                // is a distinct request that only foreground opens can issue.
                let source = with_retry_delay(
                    db,
                    &self.retry_scope,
                    &format!("source:{id}"),
                    force,
                    || fetch_external_article(client, db, id, &url, image_max),
                );
                // Report why the server had no version, not the fallback.
                if source.is_ok() || result.is_ok() {
                    result = source;
                }
                docs = load()?;
            }
        }
        if !readable(&docs) {
            return result;
        }
        ready(&docs);
        // The catalog does not say which articles were revised. Show the saved
        // text at once, then ask for this one again after each new catalog.
        let revised = format!("revised:{id}");
        if self.allow_source
            && !force
            && db.body_outdated(id).unwrap_or(false)
            && recent_failure(db, &scope, &revised, false).is_none()
        {
            let _ = self.load_body(client, db, id, false);
            if db.body_outdated(id).unwrap_or(false) {
                delay_retry(db, &scope, &revised, LACKING_DELAY, "");
            }
            let latest = load()?;
            if latest != docs {
                ready(&latest);
                docs = latest;
            }
        }
        // Image loads have their own locks. Release the article once its text
        // is committed, so an open can join a prefetch during a slow download.
        drop(_guard);
        let bodies: Vec<_> = docs
            .into_iter()
            .filter_map(|((_, tab), body)| {
                matches!(tab.as_str(), "sum" | "full" | "web" | "zh").then_some(body)
            })
            .collect();
        cache_images_parallel(
            client,
            db,
            id,
            &bodies,
            image_max,
            self.index.as_deref(),
            &self.role,
        );
        result
    }
}

// Caller supplies a cancellation check, so a fast sequence of J/K presses
// doesn't accumulate an unbounded number of speculative requests.
pub(crate) fn warm_articles(
    client: &mut Client,
    db: &Db,
    ids: &[String],
    image_max: u64,
    current: impl Fn() -> bool,
    ready: impl Fn(&str, &Documents),
) {
    if ids.is_empty() || !current() {
        return;
    }
    let mut batch = ReaderBatch::new(client, db, false);
    for id in ids {
        if !current() {
            break;
        }
        let _ = batch.fetch(client, db, id, image_max, false, |docs| ready(id, docs));
    }
}
