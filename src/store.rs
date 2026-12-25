use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

use crate::model::{
    Item, ParsedFeed, ProgressRec, ReadOp, ReadRec, Source, TodoDraft, TodoItem, TodoOp, Topic,
    apply_todo_op, clean_draft, todo_op_json, valid_read_id,
};
use crate::paths::{fnv_key, now_ms, restrict_dir, restrict_file};

#[derive(Debug)]
pub struct StoreError(pub String);

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for StoreError {}
impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self(e.to_string())
    }
}

pub struct Db {
    conn: Connection,
    pub home: PathBuf,
}

#[derive(Clone, Debug, Default)]
pub struct SyncMeta {
    pub etag: String,
    pub last_modified: String,
    pub body_hash: String,
}

#[derive(Clone, Debug, Default)]
pub struct FeedDelta {
    pub added: usize,
    pub updated: usize,
    pub skipped: usize,
}

const SCHEMA_VERSION: i64 = 6;

// An article can drop out of one snapshot and return in the next. Keep its
// bodies this long before clearing them.
const LEFT_KEEP_MS: i64 = 14 * 24 * 60 * 60 * 1000;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (
    k TEXT PRIMARY KEY,
    v TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS items (
    id TEXT PRIMARY KEY,
    date TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL DEFAULT '',
    author TEXT NOT NULL DEFAULT '',
    source TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL DEFAULT '',
    takeaway TEXT NOT NULL DEFAULT '',
    url TEXT NOT NULL DEFAULT '',
    wiki_url TEXT NOT NULL DEFAULT '',
    image TEXT NOT NULL DEFAULT '',
    image_kind TEXT NOT NULL DEFAULT '',
    image_source TEXT NOT NULL DEFAULT '',
    poster TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT '',
    scope TEXT NOT NULL DEFAULT '',
    access TEXT NOT NULL DEFAULT '',
    restricted INTEGER NOT NULL DEFAULT 0,
    themes TEXT NOT NULL DEFAULT '[]',
    tags TEXT NOT NULL DEFAULT '[]',
    topic_ids TEXT NOT NULL DEFAULT '[]',
    search_text TEXT NOT NULL DEFAULT '',
    raw_json TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS topics (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL DEFAULT '',
    updated TEXT NOT NULL DEFAULT '',
    narrative TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS topic_items (
    topic_id TEXT NOT NULL,
    item_id TEXT NOT NULL,
    pos INTEGER NOT NULL,
    PRIMARY KEY (topic_id, item_id)
);
CREATE TABLE IF NOT EXISTS documents (
    item_id TEXT NOT NULL,
    tab TEXT NOT NULL,
    body TEXT NOT NULL,
    fetched_at INTEGER NOT NULL,
    PRIMARY KEY (item_id, tab)
);
CREATE TABLE IF NOT EXISTS read_state (
    id TEXT PRIMARY KEY,
    read INTEGER NOT NULL,
    at INTEGER NOT NULL,
    how TEXT NOT NULL,
    dirty INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS progress (
    id TEXT PRIMARY KEY,
    t INTEGER NOT NULL,
    d INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    dirty INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS todos (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL DEFAULT '',
    date TEXT NOT NULL DEFAULT '',
    url TEXT NOT NULL DEFAULT '',
    note TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT '',
    feed_id TEXT NOT NULL DEFAULT '',
    source TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'todo',
    deleted INTEGER NOT NULL DEFAULT 0,
    added_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    dirty INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS outbox (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    entity TEXT NOT NULL,
    payload TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_outbox_kind ON outbox(kind, entity);
CREATE TABLE IF NOT EXISTS images (
    key TEXT PRIMARY KEY,
    url TEXT NOT NULL DEFAULT '',
    bytes INTEGER NOT NULL,
    last_access INTEGER NOT NULL,
    mime TEXT NOT NULL DEFAULT ''
);
"#;

// On the wire "zh" is a legacy alias for a summary. In the local
// documents table it holds the translation explicitly requested by the user.
fn stored_tab(tab: &str) -> String {
    if tab == "zh" {
        tab.to_owned()
    } else {
        crate::model::canon_tab(tab)
    }
}

impl Db {
    pub fn open(home: &Path) -> Result<Self, StoreError> {
        std::fs::create_dir_all(home).map_err(|e| StoreError(e.to_string()))?;
        restrict_dir(home);
        let db_path = home.join("feed.sqlite");
        let conn = Connection::open(&db_path)?;
        restrict_file(&db_path);
        // Changing the journal mode also needs a lock when two windows start.
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.pragma_update(None, "mmap_size", 67_108_864i64)?;
        conn.pragma_update(None, "cache_size", -16_000i64)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let db = Self {
            conn,
            home: home.to_path_buf(),
        };
        db.migrate()?;
        Ok(db)
    }

    /// Take the write lock before reading. A deferred transaction that reads
    /// first fails at once, ignoring busy_timeout, if another connection
    /// commits before its first write.
    fn write(&self) -> Result<Transaction<'_>, StoreError> {
        Ok(Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?)
    }

    fn migrate(&self) -> Result<(), StoreError> {
        if self.user_version()? >= SCHEMA_VERSION {
            return Ok(());
        }
        // One transaction, so an interrupted upgrade starts again from the old
        // version. Another connection may have finished it while we waited.
        let tx = self.write()?;
        let version = self.user_version()?;
        if version == 0 {
            self.conn.execute_batch(SCHEMA)?;
        }
        if version < 5 {
            self.conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS sync_meta (
                    endpoint TEXT PRIMARY KEY,
                    etag TEXT NOT NULL DEFAULT '',
                    last_modified TEXT NOT NULL DEFAULT '',
                    body_hash TEXT NOT NULL DEFAULT '',
                    updated_at INTEGER NOT NULL DEFAULT 0
                );",
            )?;
        }
        if version < 3 {
            self.conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS reader_pos (
                    item_id TEXT NOT NULL,
                    tab TEXT NOT NULL,
                    y REAL NOT NULL,
                    PRIMARY KEY (item_id, tab)
                );
                CREATE TABLE IF NOT EXISTS image_index (
                    k TEXT PRIMARY KEY,
                    shard INTEGER NOT NULL,
                    offset INTEGER NOT NULL,
                    length INTEGER NOT NULL,
                    width REAL NOT NULL,
                    height REAL NOT NULL,
                    mime TEXT NOT NULL
                );",
            )?;
            // Article scroll pixels must never be posted as video progress.
            self.conn
                .execute("DELETE FROM outbox WHERE kind='progress'", [])?;
        }
        if version < 5 {
            self.conn.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_items_date ON items(date DESC, id DESC);
                 CREATE INDEX IF NOT EXISTS idx_documents_item ON documents(item_id, tab);
                 CREATE INDEX IF NOT EXISTS idx_sync_meta_endpoint ON sync_meta(endpoint, body_hash);",
            )?;
        }
        if version < 6 {
            self.conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS item_alias (
                    alias TEXT PRIMARY KEY,
                    id TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_item_alias_id ON item_alias(id);
                CREATE TABLE IF NOT EXISTS item_left (
                    id TEXT PRIMARY KEY,
                    at INTEGER NOT NULL
                );",
            )?;
            let aliases = self.fold_items(&self.load_feed_cards()?)?;
            for alias in aliases.keys() {
                self.conn.execute("DELETE FROM items WHERE id=?1", [alias])?;
            }
        }
        if version < SCHEMA_VERSION {
            self.conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Record which feed ids are hidden behind another entry for the same
    /// article. User state and bodies stay under their own ids and are resolved
    /// when read, so nothing is lost if a later feed separates them again.
    fn fold_items(&self, items: &[Item]) -> Result<HashMap<String, String>, StoreError> {
        let aliases = crate::dedupe::aliases(items);
        if aliases != self.load_aliases()? {
            self.conn.execute("DELETE FROM item_alias", [])?;
            for (alias, id) in &aliases {
                self.conn.execute("INSERT INTO item_alias(alias, id) VALUES(?1,?2)", [alias, id])?;
            }
        }
        Ok(aliases)
    }

    pub fn load_aliases(&self) -> Result<HashMap<String, String>, StoreError> {
        let mut stmt = self.conn.prepare("SELECT alias, id FROM item_alias")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn sync_meta(&self, endpoint: &str) -> Result<Option<SyncMeta>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT etag, last_modified, body_hash FROM sync_meta WHERE endpoint=?1",
                [endpoint],
                |r| {
                    Ok(SyncMeta {
                        etag: r.get(0)?,
                        last_modified: r.get(1)?,
                        body_hash: r.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn clear_sync_meta(&self, endpoint: &str) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM sync_meta WHERE endpoint=?1", [endpoint])?;
        Ok(())
    }

    pub fn set_sync_meta(&self, endpoint: &str, meta: &SyncMeta) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO sync_meta(endpoint, etag, last_modified, body_hash, updated_at)
             VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(endpoint) DO UPDATE SET
               etag=excluded.etag, last_modified=excluded.last_modified,
               body_hash=excluded.body_hash, updated_at=excluded.updated_at",
            params![endpoint, meta.etag, meta.last_modified, meta.body_hash, now_ms()],
        )?;
        Ok(())
    }

    pub fn load_documents_for(&self, item_id: &str) -> Result<HashMap<(String, String), String>, StoreError> {
        // A body stored under a duplicate id fills a gap, but never replaces
        // the article's own copy.
        let mut stmt = self.conn.prepare(
            "SELECT tab, body FROM documents
             WHERE (item_id=?1 OR item_id IN (SELECT alias FROM item_alias WHERE id=?1)) AND tab != '检索'
             ORDER BY item_id=?1, fetched_at",
        )?;
        let rows = stmt.query_map([item_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = HashMap::new();
        for row in rows {
            let (tab, body) = row?;
            if !body.trim().is_empty() {
                out.insert((item_id.to_owned(), stored_tab(&tab)), body);
            }
        }
        Ok(out)
    }

    pub fn has_image(&self, key: &str) -> Result<bool, StoreError> {
        let bytes: Option<u64> =
            self.conn.query_row("SELECT bytes FROM images WHERE key=?1", [key], |r| r.get(0)).optional()?;
        Ok(bytes.is_some_and(|size| size > 0 && self.image_path(key).metadata().is_ok_and(|file| file.len() == size)))
    }

    // Same order and media precedence as load_feed_cards + Item::media_path,
    // without materializing the whole feed just to get a few cover URLs.
    pub fn poster_paths(&self, limit: usize) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT coalesce(
                CASE WHEN json_valid(raw_json) THEN nullif(json_extract(raw_json, '$.thumb'), '') END,
                nullif(poster, ''), image)
             FROM items ORDER BY date DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], |r| r.get::<_, String>(0))?;
        let mut paths = rows.collect::<Result<Vec<_>, _>>()?;
        paths.retain(|path| !path.is_empty());
        Ok(paths)
    }

    pub fn upsert_feed_incremental(&self, feed: &ParsedFeed) -> Result<FeedDelta, StoreError> {
        let mut delta = FeedDelta::default();
        let tx = self.write()?;
        // An empty list is never a reason to clear the library.
        if !feed.items.is_empty() {
            delta.updated += self.retire_missing(&feed.items)?;
        }
        for it in &feed.items {
            if self.is_alias(&it.id)? {
                continue;
            }
            let prev: Option<String> = tx
                .query_row("SELECT raw_json FROM items WHERE id=?1", [&it.id], |r| r.get(0))
                .optional()?;
            match prev {
                None => delta.added += 1,
                Some(raw) if raw == it.raw => {
                    delta.skipped += 1;
                    continue;
                }
                Some(_) => delta.updated += 1,
            }
            tx.execute(
                "INSERT INTO items(id, date, title, author, source, category, takeaway, url, wiki_url, image, image_kind, image_source, poster, kind, scope, access, restricted, themes, tags, topic_ids, search_text, raw_json)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22)
                 ON CONFLICT(id) DO UPDATE SET
                   date=excluded.date, title=excluded.title, author=excluded.author, source=excluded.source,
                   category=excluded.category, takeaway=excluded.takeaway, url=excluded.url, wiki_url=excluded.wiki_url,
                   image=excluded.image, image_kind=excluded.image_kind, image_source=excluded.image_source,
                   poster=excluded.poster, kind=excluded.kind, scope=excluded.scope, access=excluded.access,
                   restricted=excluded.restricted, themes=excluded.themes, tags=excluded.tags,
                   topic_ids=excluded.topic_ids, search_text=excluded.search_text, raw_json=excluded.raw_json",
                params![
                    it.id, it.date, it.title, it.author, it.source, it.category, it.takeaway, it.url, it.wiki_url,
                    it.image, it.image_kind, it.image_source, it.poster, it.kind, it.scope, it.access,
                    it.restricted as i64,
                    serde_json::to_string(&it.themes).unwrap_or_else(|_| "[]".into()),
                    serde_json::to_string(&it.tags).unwrap_or_else(|_| "[]".into()),
                    serde_json::to_string(&it.topic_ids).unwrap_or_else(|_| "[]".into()),
                    it.search_blob(),
                    it.raw,
                ],
            )?;
        }
        if !feed.topics.is_empty() {
            let mut topic_keep = std::collections::HashSet::new();
            for (ti, topic) in feed.topics.iter().enumerate() {
                topic_keep.insert(topic.id.clone());
                let prev: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT title, updated, narrative FROM topics WHERE id=?1",
                        [&topic.id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let same = prev.as_ref().is_some_and(|(t, u, n)| {
                    t == &topic.title && u == &topic.updated && n == &topic.narrative
                });
                if same {
                    delta.skipped += 1;
                } else {
                    if prev.is_some() {
                        delta.updated += 1;
                    } else {
                        delta.added += 1;
                    }
                    tx.execute(
                        "INSERT INTO topics(id, title, updated, narrative) VALUES(?1,?2,?3,?4)
                         ON CONFLICT(id) DO UPDATE SET title=excluded.title, updated=excluded.updated, narrative=excluded.narrative",
                        params![topic.id, topic.title, topic.updated, topic.narrative],
                    )?;
                }
                let mut stmt = tx.prepare(
                    "SELECT item_id FROM topic_items WHERE topic_id=?1 ORDER BY pos, item_id",
                )?;
                let prev_items = stmt
                    .query_map([&topic.id], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);
                if prev_items != topic.items {
                    tx.execute("DELETE FROM topic_items WHERE topic_id=?1", [&topic.id])?;
                    for (pos, item_id) in topic.items.iter().enumerate() {
                        tx.execute(
                            "INSERT OR REPLACE INTO topic_items(topic_id, item_id, pos) VALUES(?1,?2,?3)",
                            params![topic.id, item_id, pos as i64 + ti as i64 * 1000],
                        )?;
                    }
                }
            }
            let mut stmt = tx.prepare("SELECT id FROM topics")?;
            let ids = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);
            for id in ids {
                if !topic_keep.contains(&id) {
                    tx.execute("DELETE FROM topic_items WHERE topic_id=?1", [&id])?;
                    tx.execute("DELETE FROM topics WHERE id=?1", [&id])?;
                }
            }
        }
        if !feed.updated.is_empty() {
            let prev: Option<String> = tx
                .query_row("SELECT v FROM meta WHERE k='feed_updated'", [], |r| r.get(0))
                .optional()?;
            if prev.as_deref() != Some(feed.updated.as_str()) {
                tx.execute(
                    "INSERT INTO meta(k, v) VALUES('feed_updated', ?1) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
                    [&feed.updated],
                )?;
            }
        }
        tx.commit()?;
        Ok(delta)
    }

    fn is_alias(&self, id: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM item_alias WHERE alias=?1)")?
            .query_row([id], |r| r.get(0))?)
    }

    /// Fold duplicates and drop rows the new feed no longer shows. Returns how
    /// many visible rows went away.
    fn retire_missing(&self, items: &[Item]) -> Result<usize, StoreError> {
        let before: Vec<String> = {
            let mut stmt = self.conn.prepare("SELECT id FROM items UNION SELECT alias FROM item_alias")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let aliases = self.fold_items(items)?;
        let published: std::collections::HashSet<&str> = items.iter().map(|it| it.id.as_str()).collect();
        let now = now_ms();
        let mut removed = 0;
        for id in &before {
            let listed = published.contains(id.as_str());
            if !listed || aliases.contains_key(id) {
                removed += self.conn.execute("DELETE FROM items WHERE id=?1", [id])?;
            }
            if !listed {
                self.conn.execute("INSERT OR IGNORE INTO item_left(id, at) VALUES(?1,?2)", params![id, now])?;
            }
        }
        for id in published {
            self.conn.prepare_cached("DELETE FROM item_left WHERE id=?1")?.execute([id])?;
        }
        let expired = now - LEFT_KEEP_MS;
        self.conn.execute(
            "DELETE FROM documents WHERE item_id IN (SELECT id FROM item_left WHERE at<?1)",
            [expired],
        )?;
        self.conn.execute("DELETE FROM item_left WHERE at<?1", [expired])?;
        Ok(removed)
    }

    pub fn user_version(&self) -> Result<i64, StoreError> {
        Ok(self.conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT v FROM meta WHERE k=?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO meta(k, v) VALUES(?1, ?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
            params![key, value],
        )?;
        Ok(())
    }

    /// Number of creator edits saved so far. A snapshot requested before one
    /// must not replace its result.
    pub fn creator_edits(&self) -> Result<u64, StoreError> {
        Ok(self.meta("creator_edits")?.and_then(|n| n.parse().ok()).unwrap_or(0))
    }

    pub fn save_creator_edit(&self, state: &str) -> Result<(), StoreError> {
        let tx = self.write()?;
        self.set_meta("creator_state", state)?;
        self.set_meta("creator_edits", &(self.creator_edits()? + 1).to_string())?;
        Ok(tx.commit()?)
    }

    /// Save a downloaded snapshot unless an edit finished after `edits` was
    /// read. Returns the state that is now stored.
    pub fn save_creator_snapshot(&self, state: &str, edits: u64) -> Result<String, StoreError> {
        let tx = self.write()?;
        if self.creator_edits()? != edits {
            if let Some(latest) = self.meta("creator_state")? {
                return Ok(latest);
            }
        }
        self.set_meta("creator_state", state)?;
        tx.commit()?;
        Ok(state.to_owned())
    }

    pub fn replace_feed(&self, feed: &ParsedFeed) -> Result<(), StoreError> {
        self.upsert_feed_incremental(feed).map(|_| ())
    }

    pub fn article_url(&self, id: &str) -> Result<Option<String>, StoreError> {
        Ok(self.conn.query_row("SELECT url FROM items WHERE id=?1", [id], |r| r.get(0)).optional()?)
    }

    /// Only IDs are needed to schedule work. Never decode the entire library here.
    pub fn reading_queue(&self, prefer: &[String], limit: usize) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT i.id FROM items i LEFT JOIN read_state r ON i.id=r.id
             ORDER BY coalesce(r.read,0), i.date DESC, i.id DESC",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut seen = std::collections::HashSet::new();
        let mut ids = Vec::new();
        for id in prefer.iter().cloned().map(Ok).chain(rows) {
            let id = id?;
            if !id.is_empty() && seen.insert(id.clone()) {
                ids.push(id);
                if limit > 0 && ids.len() >= limit {
                    break;
                }
            }
        }
        Ok(ids)
    }

    pub fn load_feed_cards(&self) -> Result<Vec<Item>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, date, title, author, source, category, takeaway, url, wiki_url, image, image_kind, image_source, poster, kind, scope, access, restricted, themes, tags, topic_ids, raw_json
             FROM items ORDER BY date DESC, id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            let raw: String = r.get(20)?;
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(item) = crate::model::parse_stored_item(&v, Some(&raw)) {
                    return Ok(item);
                }
            }
            let themes: String = r.get(17)?;
            let tags: String = r.get(18)?;
            let topic_ids: String = r.get(19)?;
            Ok(Item {
                id: r.get(0)?,
                date: r.get(1)?,
                title: r.get(2)?,
                author: r.get(3)?,
                source: r.get(4)?,
                category: r.get(5)?,
                takeaway: r.get(6)?,
                url: r.get(7)?,
                wiki_url: r.get(8)?,
                image: r.get(9)?,
                image_kind: r.get(10)?,
                image_source: r.get(11)?,
                poster: r.get(12)?,
                kind: r.get(13)?,
                scope: r.get(14)?,
                access: r.get(15)?,
                restricted: r.get::<_, i64>(16)? != 0,
                themes: serde_json::from_str(&themes).unwrap_or_default(),
                tags: serde_json::from_str(&tags).unwrap_or_default(),
                topic_ids: serde_json::from_str(&topic_ids).unwrap_or_default(),
                raw,
                ..Item::default()
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn load_items(&self) -> Result<Vec<Item>, StoreError> {
        self.load_feed_cards()
    }

    pub fn load_topics(&self) -> Result<Vec<Topic>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, updated, narrative FROM topics ORDER BY updated DESC, id",
        )?;
        let topics = stmt.query_map([], |r| {
            Ok(Topic {
                id: r.get(0)?,
                title: r.get(1)?,
                updated: r.get(2)?,
                narrative: r.get(3)?,
                items: Vec::new(),
            })
        })?;
        let mut out = Vec::new();
        for row in topics {
            out.push(row?);
        }
        for topic in &mut out {
            let mut stmt = self.conn.prepare(
                "SELECT coalesce(a.id, t.item_id) FROM topic_items t LEFT JOIN item_alias a ON a.alias=t.item_id
                 WHERE t.topic_id=?1 ORDER BY t.pos, t.item_id",
            )?;
            let ids = stmt.query_map([&topic.id], |r| r.get::<_, String>(0))?;
            for id in ids {
                let id = id?;
                if !topic.items.contains(&id) {
                    topic.items.push(id);
                }
            }
        }
        Ok(out)
    }

    pub fn sources_from_items(items: &[Item]) -> Vec<Source> {
        let mut out = Vec::new();
        for it in items {
            if !it.source.is_empty() && !out.iter().any(|s: &Source| s.key == it.source) {
                out.push(Source {
                    key: it.source.clone(),
                    label: it.source.clone(),
                });
            }
        }
        out.sort_by(|a, b| a.label.cmp(&b.label));
        out
    }

    pub fn search_ids(&self, query: &str) -> Result<Vec<String>, StoreError> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            let mut stmt = self.conn.prepare("SELECT id FROM items ORDER BY date DESC, id DESC")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            return Ok(out);
        }
        let terms: Vec<&str> = q.split_whitespace().collect();
        let fold_body = q.chars().any(char::is_lowercase);
        // search_text is the lowercased Item::search_blob from both feed write paths.
        // Resolve current topic titles as they can change without an item update.
        let mut items = self.conn.prepare(
            "SELECT i.id, i.search_text, i.source,
                    (SELECT group_concat(t.title, ' ')
                     FROM json_each(i.topic_ids) AS topic JOIN topics t ON t.id = topic.value)
             FROM items i ORDER BY i.date DESC, i.id DESC",
        )?;
        let mut documents = self.conn.prepare(
            "SELECT body FROM documents
             WHERE item_id=?1 OR item_id IN (SELECT alias FROM item_alias WHERE id=?1)",
        )?;
        let mut ids = Vec::new();
        let mut missing = Vec::with_capacity(terms.len());
        let mut rows = items.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let mut blob: String = row.get(1)?;
            let source: String = row.get(2)?;
            blob.push(' ');
            blob.push_str(&crate::labels::source_label(&source).to_lowercase());
            if let Some(titles) = row.get::<_, Option<String>>(3)? {
                blob.push(' ');
                blob.push_str(&titles.to_lowercase());
            }
            missing.clear();
            missing.extend(terms.iter().copied().filter(|term| !blob.contains(*term)));
            // Terms may occur on different tabs. Stream only this item's bodies
            // and stop as soon as all terms have matched.
            if !missing.is_empty() {
                let mut docs = documents.query([&id])?;
                while let Some(doc) = docs.next()? {
                    let body = doc.get_ref(0)?.as_str().map_err(|e| StoreError(e.to_string()))?;
                    let lower = fold_body.then(|| body.to_lowercase());
                    let text = lower.as_deref().unwrap_or(body);
                    missing.retain(|term| !text.contains(*term));
                    if missing.is_empty() {
                        break;
                    }
                }
            }
            if missing.is_empty() {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    pub fn put_documents(&self, rows: &[(String, String, String)]) -> Result<usize, StoreError> {
        let delta = self.put_documents_delta(rows)?;
        Ok(delta.added + delta.updated)
    }

    pub fn put_documents_delta(&self, rows: &[(String, String, String)]) -> Result<FeedDelta, StoreError> {
        let mut delta = FeedDelta::default();
        if rows.is_empty() {
            return Ok(delta);
        }
        // Serialize comparison and updates with any foreground article writes.
        let tx = self.write()?;
        {
            let mut compare = tx.prepare("SELECT body=?3 FROM documents WHERE item_id=?1 AND tab=?2")?;
            let mut upsert = tx.prepare(
                "INSERT INTO documents(item_id, tab, body, fetched_at) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(item_id, tab) DO UPDATE SET body=excluded.body, fetched_at=excluded.fetched_at",
            )?;
            let fetched_at = now_ms();
            for (item_id, tab, body) in rows {
                let same: Option<bool> = compare.query_row(params![item_id, tab, body], |r| r.get(0)).optional()?;
                match same {
                    Some(true) => {
                        delta.skipped += 1;
                        continue;
                    }
                    Some(false) => delta.updated += 1,
                    None => delta.added += 1,
                }
                upsert.execute(params![item_id, tab, body, fetched_at])?;
            }
        }
        tx.commit()?;
        Ok(delta)
    }

    pub fn put_document(&self, item_id: &str, tab: &str, body: &str) -> Result<(), StoreError> {
        if let Ok(Some(prev)) = self.document(item_id, tab) {
            if prev == body {
                return Ok(());
            }
        }
        self.conn.execute(
            "INSERT INTO documents(item_id, tab, body, fetched_at) VALUES(?1,?2,?3,?4)
             ON CONFLICT(item_id, tab) DO UPDATE SET body=excluded.body, fetched_at=excluded.fetched_at",
            params![item_id, tab, body, now_ms()],
        )?;
        Ok(())
    }

    /// Whether a saved body predates the reading catalog and may since have been
    /// revised. Summaries come with the catalog, so they are always current.
    pub fn body_outdated(&self, item_id: &str) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM documents WHERE item_id=?1 AND tab IN ('full','web')
             AND fetched_at < (SELECT CAST(v AS INTEGER) FROM meta WHERE k='catalog_changed_at'))",
            [item_id],
            |r| r.get(0),
        )?)
    }

    /// The server confirmed these bodies, whether or not the text changed.
    pub fn confirm_bodies(&self, item_id: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE documents SET fetched_at=?2 WHERE item_id=?1 AND tab IN ('full','web')",
            params![item_id, now_ms()],
        )?;
        Ok(())
    }

    pub fn document(&self, item_id: &str, tab: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT body FROM documents WHERE item_id=?1 AND tab=?2",
                params![item_id, tab],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn load_documents(&self) -> Result<HashMap<(String, String), String>, StoreError> {
        let mut stmt =
            self.conn.prepare("SELECT item_id, tab, body FROM documents WHERE tab != '检索' ORDER BY fetched_at")?;
        let rows =
            stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
        let mut out = HashMap::new();
        for row in rows {
            let (id, tab, body) = row?;
            let tab = stored_tab(&tab);
            out.insert((id, tab), body);
        }
        Ok(out)
    }

    pub fn set_read(&self, id: &str, read: bool, at: i64, how: &str) -> Result<(), StoreError> {
        if !valid_read_id(id) {
            return Err(StoreError("bad id".into()));
        }
        let how = crate::model::normalize_how(how);
        let tx = self.write()?;
        tx.execute(
            "INSERT INTO read_state(id, read, at, how, dirty) VALUES(?1,?2,?3,?4,1)
             ON CONFLICT(id) DO UPDATE SET read=excluded.read, at=excluded.at, how=excluded.how, dirty=1",
            params![id, read as i64, at, how],
        )?;
        let payload = serde_json::json!({"id": id, "read": read, "at": at, "how": how}).to_string();
        tx.execute("DELETE FROM outbox WHERE kind='read' AND entity=?1", [id])?;
        tx.execute(
            "INSERT INTO outbox(kind, entity, payload, created_at) VALUES('read', ?1, ?2, ?3)",
            params![id, payload, now_ms()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn load_read(&self) -> Result<HashMap<String, ReadRec>, StoreError> {
        let mut stmt = self.conn.prepare("SELECT id, read, at, how, dirty FROM read_state")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                ReadRec {
                    read: r.get::<_, i64>(1)? != 0,
                    at: r.get(2)?,
                    how: r.get(3)?,
                    dirty: r.get::<_, i64>(4)? != 0,
                },
            ))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (id, rec) = row?;
            out.insert(id, rec);
        }
        Ok(out)
    }

    pub fn replace_read(&self, map: &HashMap<String, ReadRec>) -> Result<(), StoreError> {
        let tx = self.write()?;
        for (id, rec) in map {
            tx.execute(
                "INSERT INTO read_state(id, read, at, how, dirty) VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(id) DO UPDATE SET read=excluded.read, at=excluded.at, how=excluded.how, dirty=excluded.dirty
                 WHERE excluded.at >= read_state.at",
                params![id, rec.read as i64, rec.at, rec.how, rec.dirty as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn play_ids(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT json_extract(raw_json,'$.play.id') FROM items
             WHERE json_valid(raw_json) AND json_type(raw_json,'$.play.id')='text'
             AND json_extract(raw_json,'$.play.id') != '' ORDER BY date DESC, id DESC",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn set_progress(&self, id: &str, t: i64, d: i64) -> Result<(), StoreError> {
        self.set_video_progress(id, t, d)
    }

    /// `/api/progress` is only for video `play.id`, with `t`/`d` in seconds.
    pub fn set_video_progress(&self, play_id: &str, t: i64, d: i64) -> Result<(), StoreError> {
        let play_ids = self.play_ids()?;
        if !crate::model::is_play_progress_id(play_id, &play_ids) {
            return Err(StoreError("progress is only for play.id".into()));
        }
        let t = t.clamp(0, 1_000_000);
        let d = d.clamp(0, 1_000_000);
        let payload = crate::model::progress_payload(play_id, t, d).to_string();
        let tx = self.write()?;
        tx.execute(
            "INSERT INTO progress(id, t, d, updated_at, dirty) VALUES(?1,?2,?3,?4,1)
             ON CONFLICT(id) DO UPDATE SET t=excluded.t, d=excluded.d, updated_at=excluded.updated_at, dirty=1",
            params![play_id, t, d, now_ms()],
        )?;
        tx.execute(
            "INSERT INTO outbox(kind, entity, payload, created_at) VALUES('progress', ?1, ?2, ?3)",
            params![play_id, payload, now_ms()],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_reader_pos(&self, item_id: &str, tab: &str, y: f32) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO reader_pos(item_id, tab, y) VALUES(?1,?2,?3)
             ON CONFLICT(item_id, tab) DO UPDATE SET y=excluded.y",
            params![item_id, tab, y as f64],
        )?;
        Ok(())
    }

    pub fn reader_pos(&self, item_id: &str, tab: &str) -> Result<Option<f32>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT y FROM reader_pos
                 WHERE (item_id=?1 OR item_id IN (SELECT alias FROM item_alias WHERE id=?1)) AND tab=?2
                 ORDER BY item_id=?1 DESC, y DESC LIMIT 1",
                params![item_id, tab],
                |r| r.get::<_, f64>(0),
            )
            .optional()?
            .map(|y| y as f32))
    }

    pub fn put_image_index(&self, key: &str, img: &crate::reader::ImgRef) -> Result<(), StoreError> {
        self.conn
            .prepare_cached(
                "INSERT INTO image_index(k, shard, offset, length, width, height, mime)
             VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(k) DO UPDATE SET shard=excluded.shard, offset=excluded.offset, length=excluded.length,
               width=excluded.width, height=excluded.height, mime=excluded.mime
             WHERE (shard,offset,length,width,height,mime) IS NOT
                   (excluded.shard,excluded.offset,excluded.length,excluded.width,excluded.height,excluded.mime)",
            )?
            .execute(params![
                key,
                img.shard,
                img.offset as i64,
                img.length as i64,
                img.width as f64,
                img.height as f64,
                img.mime
            ])?;
        Ok(())
    }

    pub fn put_image_indexes(&self, images: &HashMap<String, crate::reader::ImgRef>) -> Result<(), StoreError> {
        let tx = self.write()?;
        for (key, image) in images {
            self.put_image_index(key, image)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn image_index(&self, key: &str) -> Result<Option<crate::reader::ImgRef>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT shard, offset, length, width, height, mime FROM image_index WHERE k=?1",
                [key],
                |r| {
                    Ok(crate::reader::ImgRef {
                        shard: r.get(0)?,
                        offset: r.get::<_, i64>(1)? as usize,
                        length: r.get::<_, i64>(2)? as usize,
                        width: r.get::<_, f64>(3)? as f32,
                        height: r.get::<_, f64>(4)? as f32,
                        mime: r.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn load_progress(&self) -> Result<HashMap<String, ProgressRec>, StoreError> {
        let mut stmt = self.conn.prepare("SELECT id, t, d, updated_at, dirty FROM progress")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                ProgressRec {
                    t: r.get(1)?,
                    d: r.get(2)?,
                    updated_at: r.get(3)?,
                    dirty: r.get::<_, i64>(4)? != 0,
                },
            ))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (id, rec) = row?;
            out.insert(id, rec);
        }
        Ok(out)
    }

    pub(crate) fn ack_progress(&self, id: &str, seqs: &[i64], rec: &ProgressRec) -> Result<(), StoreError> {
        let tx = self.write()?;
        for seq in seqs {
            tx.execute("DELETE FROM outbox WHERE seq=?1", [seq])?;
        }
        self.apply_progress_server(id, rec)?;
        tx.commit()?;
        Ok(())
    }

    pub fn apply_progress_server(&self, id: &str, rec: &ProgressRec) -> Result<(), StoreError> {
        // A newer local seek may have been queued during the network request.
        // Only the caller that posted an outbox row may acknowledge its sequence.
        self.conn.execute(
            "INSERT INTO progress(id, t, d, updated_at, dirty)
             SELECT ?1,?2,?3,?4,0 WHERE NOT EXISTS (
               SELECT 1 FROM outbox WHERE kind='progress' AND entity=?1
             )
             ON CONFLICT(id) DO UPDATE SET t=excluded.t, d=excluded.d, updated_at=excluded.updated_at, dirty=0
             WHERE progress.dirty=1 OR progress.updated_at<=excluded.updated_at",
            params![id, rec.t, rec.d, rec.updated_at],
        )?;
        Ok(())
    }

    pub fn enqueue_todo(&self, op: &TodoOp) -> Result<(), StoreError> {
        let entity = match op {
            TodoOp::Add { item } | TodoOp::Import { item } => item.id.clone(),
            TodoOp::Status { id, .. } | TodoOp::Remove { id } | TodoOp::Restore { id } | TodoOp::Exported { id } => {
                id.clone()
            }
        };
        if !valid_read_id(&entity) {
            return Err(StoreError("bad id".into()));
        }
        let tx = self.write()?;
        let mut items = self.todo_map()?;
        let err = apply_todo_op(&mut items, op, now_ms());
        if let Some(err) = err {
            return Err(StoreError(err));
        }
        if let Some(item) = items.get(&entity) {
            tx.execute(
                "INSERT INTO todos(id, title, category, date, url, note, kind, feed_id, source, status, deleted, added_at, updated_at, dirty)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,1)
                 ON CONFLICT(id) DO UPDATE SET title=excluded.title, category=excluded.category, date=excluded.date,
                   url=excluded.url, note=excluded.note, kind=excluded.kind, feed_id=excluded.feed_id, source=excluded.source,
                   status=excluded.status, deleted=excluded.deleted, added_at=excluded.added_at, updated_at=excluded.updated_at, dirty=1",
                params![
                    item.id, item.title, item.category, item.date, item.url, item.note, item.kind, item.feed_id,
                    item.source, item.status, item.deleted as i64, item.added_at, item.updated_at
                ],
            )?;
        }
        tx.execute(
            "INSERT INTO outbox(kind, entity, payload, created_at) VALUES('todo', ?1, ?2, ?3)",
            params![entity, todo_op_json(op).to_string(), now_ms()],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn todo_map(&self) -> Result<HashMap<String, TodoItem>, StoreError> {
        let list = self.load_todos()?;
        Ok(list.into_iter().map(|t| (t.id.clone(), t)).collect())
    }

    pub fn load_todos(&self) -> Result<Vec<TodoItem>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, category, date, url, note, kind, feed_id, source, status, deleted, added_at, updated_at, dirty
             FROM todos ORDER BY date DESC, added_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(TodoItem {
                id: r.get(0)?,
                title: r.get(1)?,
                category: r.get(2)?,
                date: r.get(3)?,
                url: r.get(4)?,
                note: r.get(5)?,
                kind: r.get(6)?,
                feed_id: r.get(7)?,
                source: r.get(8)?,
                status: r.get(9)?,
                deleted: r.get::<_, i64>(10)? != 0,
                added_at: r.get(11)?,
                updated_at: r.get(12)?,
                dirty: r.get::<_, i64>(13)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn replace_todos(&self, items: &[TodoItem]) -> Result<(), StoreError> {
        // The user may have edited a task while the server snapshot was in flight.
        // Check under the same write lock as the replace, including after a flush.
        let tx = self.write()?;
        let pending: bool =
            tx.query_row("SELECT EXISTS(SELECT 1 FROM outbox WHERE kind='todo')", [], |row| row.get(0))?;
        if pending {
            return Ok(());
        }
        tx.execute("DELETE FROM todos", [])?;
        for item in items {
            tx.execute(
                "INSERT INTO todos(id, title, category, date, url, note, kind, feed_id, source, status, deleted, added_at, updated_at, dirty)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,0)",
                params![
                    item.id, item.title, item.category, item.date, item.url, item.note, item.kind, item.feed_id,
                    item.source, item.status, item.deleted as i64, item.added_at, item.updated_at
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn has_pending(&self) -> Result<bool, StoreError> {
        Ok(self.conn.query_row("SELECT EXISTS(SELECT 1 FROM outbox)", [], |row| row.get(0))?)
    }

    pub fn outbox(&self) -> Result<Vec<OutboxRow>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT seq, kind, entity, payload, created_at FROM outbox ORDER BY seq",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(OutboxRow {
                seq: r.get(0)?,
                kind: r.get(1)?,
                entity: r.get(2)?,
                payload: r.get(3)?,
                created_at: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn ack(&self, seqs: &[i64]) -> Result<(), StoreError> {
        let tx = self.write()?;
        for seq in seqs {
            tx.execute("DELETE FROM outbox WHERE seq=?1", [seq])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn image_dir(&self) -> PathBuf {
        self.home.join("images")
    }

    pub fn image_path(&self, key: &str) -> PathBuf {
        self.image_dir().join(key)
    }

    pub fn put_image(&self, url: &str, bytes: &[u8], max_bytes: u64) -> Result<Option<String>, StoreError> {
        if bytes.is_empty() || bytes.len() as u64 > max_bytes {
            return Ok(None);
        }
        let key = fnv_key(url);
        let path = self.image_path(&key);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| StoreError(e.to_string()))?;
        }
        crate::paths::write_atomic(&path, bytes).map_err(StoreError)?;
        self.conn.execute(
            "INSERT INTO images(key, url, bytes, last_access, mime) VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(key) DO UPDATE SET url=excluded.url, bytes=excluded.bytes, last_access=excluded.last_access, mime=excluded.mime",
            params![key, url, bytes.len() as i64, now_ms(), sniff(bytes)],
        )?;
        self.evict(max_bytes)?;
        Ok(Some(key))
    }

    pub fn touch_image(&self, key: &str) -> Result<Option<PathBuf>, StoreError> {
        if !self.has_image(key)? {
            return Ok(None);
        }
        self.conn.execute("UPDATE images SET last_access=?1 WHERE key=?2", params![now_ms(), key])?;
        Ok(Some(self.image_path(key)))
    }

    pub fn image_usage(&self) -> Result<u64, StoreError> {
        let n: i64 = self
            .conn
            .query_row("SELECT COALESCE(SUM(bytes), 0) FROM images", [], |r| r.get(0))?;
        Ok(n.max(0) as u64)
    }

    pub fn clear_images(&self) -> Result<(), StoreError> {
        let dir = self.image_dir();
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| StoreError(e.to_string()))?;
        }
        self.conn.execute("DELETE FROM images", [])?;
        Ok(())
    }

    pub fn set_image_max_and_evict(&self, max_bytes: u64) -> Result<(), StoreError> {
        self.evict(max_bytes)
    }

    fn evict(&self, max_bytes: u64) -> Result<(), StoreError> {
        loop {
            let total: i64 = self
                .conn
                .query_row("SELECT COALESCE(SUM(bytes), 0) FROM images", [], |r| r.get(0))?;
            if (total.max(0) as u64) <= max_bytes {
                break;
            }
            let row: Option<(String,)> = self
                .conn
                .query_row(
                    "SELECT key FROM images ORDER BY last_access ASC, key ASC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?,)),
                )
                .optional()?;
            let Some((key,)) = row else { break };
            let _ = std::fs::remove_file(self.image_path(&key));
            self.conn.execute("DELETE FROM images WHERE key=?1", [&key])?;
        }
        Ok(())
    }
}

/// Copy a library that may be in use. Copying the database and its WAL file
/// separately could combine two different moments.
pub(crate) fn copy_database(from: &Path, to: &Path) -> Result<(), String> {
    let source = Db::open(from).map_err(|e| e.to_string())?;
    let temp = to.join("feed.sqlite.copy");
    let _ = std::fs::remove_file(&temp);
    source.conn.execute("VACUUM INTO ?1", [temp.to_string_lossy()]).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, to.join("feed.sqlite")).map_err(|e| e.to_string())
}

fn sniff(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else if bytes.starts_with(b"<svg") || bytes.starts_with(b"<?xml") {
        "image/svg+xml"
    } else {
        "application/octet-stream"
    }
}

#[derive(Clone, Debug)]
pub struct OutboxRow {
    pub seq: i64,
    pub kind: String,
    pub entity: String,
    pub payload: String,
    pub created_at: i64,
}

pub fn read_op_from_payload(payload: &str) -> Option<ReadOp> {
    let v: serde_json::Value = serde_json::from_str(payload).ok()?;
    Some(ReadOp {
        id: v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        read: v.get("read").and_then(|x| x.as_bool()).unwrap_or(false),
        at: v.get("at").and_then(|x| x.as_i64()).unwrap_or(0),
        how: v.get("how").and_then(|x| x.as_str()).unwrap_or("manual").to_string(),
    })
}

pub fn draft_from_item(item: &Item) -> TodoDraft {
    clean_draft(&TodoDraft {
        id: item.id.clone(),
        title: item.title.clone(),
        category: item.category.clone(),
        date: item.date.clone(),
        url: item.url.clone(),
        note: String::new(),
        kind: item.kind.clone(),
        feed_id: item.id.clone(),
        source: "site".into(),
        canvas_status: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{parse_feed, TodoOp};

    fn tmp() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let p = std::env::temp_dir().join(format!(
            "df-store-{}-{}-{}",
            std::process::id(),
            now_ms(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn stale_snapshot_cannot_overwrite_a_concurrent_local_mark() {
        let home = tmp();
        let db = Db::open(&home).unwrap();
        let id = "abcd1234";
        db.set_read(id, true, 510, "manual").unwrap();
        let apply = |at| {
            db.replace_read(&HashMap::from([(
                id.into(),
                ReadRec { read: false, at, how: "manual".into(), dirty: false },
            )]))
            .unwrap()
        };
        apply(500);
        assert!(db.load_read().unwrap()[id].read);
        apply(510);
        assert!(!db.load_read().unwrap()[id].read);
        drop(db);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn reading_keeps_translations_separate_and_skips_the_search_index() {
        let home = tmp();
        let db = Db::open(&home).unwrap();
        for (tab, text) in [("中文摘要", "概要"), ("zh", "译文"), ("检索", "索引")] {
            db.put_document("example", tab, text).unwrap();
        }
        for docs in [db.load_documents().unwrap(), db.load_documents_for("example").unwrap()] {
            assert_eq!(docs.len(), 2);
            assert_eq!(docs[&("example".into(), "sum".into())], "概要");
            assert_eq!(docs[&("example".into(), "zh".into())], "译文");
        }
        drop(db);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn schema_roundtrip_and_chinese_search() {
        let home = tmp();
        let db = Db::open(&home).unwrap();
        assert_eq!(db.user_version().unwrap(), SCHEMA_VERSION);
        let feed = parse_feed(include_str!("../fixtures/sample_items.json")).unwrap();
        db.replace_feed(&feed).unwrap();
        let again = Db::open(&home).unwrap();
        assert_eq!(again.user_version().unwrap(), SCHEMA_VERSION);
        let items = again.load_items().unwrap();
        assert_eq!(items.len(), 3);
        assert!(items.iter().find(|i| i.id == "a8b2f6f851").unwrap().restricted);
        let hits = again.search_ids("国际象棋").unwrap();
        assert_eq!(hits, vec!["ab32ee925d".to_string()]);
        let hits = again.search_ids("铅").unwrap();
        assert_eq!(hits, vec!["a8b2f6f851".to_string()]);
        assert!(again.search_ids("不存在的词").unwrap().is_empty());
        again.put_document("8eda479beb", "中文摘要", "空间股份的离线全文").unwrap();
        let hits = again.search_ids("空间股份").unwrap();
        assert_eq!(hits, vec!["8eda479beb".to_string()]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(home.join("feed.sqlite")).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            let dir_mode = std::fs::metadata(&home).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
        }
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn search_combines_metadata_topics_and_tabs_in_feed_order() {
        let home = tmp();
        let db = Db::open(&home).unwrap();
        let mut feed = parse_feed(
            r#"{
                "topics": {"t1": {"title": "第一专题"}, "t2": {"title": "Café 新闻"}},
                "items": [
                    {"id":"cccc3333","date":"2026-01-01","title":"报道","source":"wechat"},
                    {"id":"aaaa1111","date":"2026-01-02","title":"报道","source":"wechat"},
                    {"id":"bbbb2222","date":"2026-01-02","title":"报道","source":"wechat",
                     "topics":["t1","t2"],"author":"Alex","category":"技术",
                     "takeaway":"见闻","themes":["ai"],"tags":["阅读"]}
                ]
            }"#,
        )
        .unwrap();
        db.upsert_feed_incremental(&feed).unwrap();
        db.put_document("bbbb2222", "sum", "简述 100%").unwrap();
        db.put_document("bbbb2222", "full", "RÉSUMÉ 全文").unwrap();
        db.put_document("aaaa1111", "检索", "简述").unwrap();
        db.put_document("cccc3333", "web", "全文").unwrap();

        let order = ["bbbb2222", "aaaa1111", "cccc3333"];
        assert_eq!(db.search_ids("  ").unwrap(), order);
        assert_eq!(db.search_ids("公众号 WeChat 报道").unwrap(), order);
        assert_eq!(db.search_ids("简述 全文").unwrap(), ["bbbb2222"]);
        assert_eq!(db.search_ids("简述 %").unwrap(), ["bbbb2222"]);
        let query = "公众号 Café 第一专题 技术 alex 见闻 ai 阅读 简述 résumé";
        assert_eq!(db.search_ids(query).unwrap(), ["bbbb2222"]);

        // Topic titles refresh independently from the cached article metadata.
        feed.topics.iter_mut().find(|t| t.id == "t2").unwrap().title = "新专题".into();
        db.upsert_feed_incremental(&feed).unwrap();
        assert!(db.search_ids(query).unwrap().is_empty());
        assert_eq!(db.search_ids("新专题 全文").unwrap(), ["bbbb2222"]);
        drop(db);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn image_lru_evicts_least_recently_used() {
        let home = tmp();
        let db = Db::open(&home).unwrap();
        let max = 1000u64;
        let a = vec![1u8; 400];
        let b = vec![2u8; 400];
        let c = vec![3u8; 400];
        let ka = db.put_image("https://example.test/a", &a, max).unwrap().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let kb = db.put_image("https://example.test/b", &b, max).unwrap().unwrap();
        assert_eq!(db.image_usage().unwrap(), 800);
        std::thread::sleep(std::time::Duration::from_millis(5));
        db.touch_image(&ka).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let kc = db.put_image("https://example.test/c", &c, max).unwrap().unwrap();
        assert!(db.touch_image(&ka).unwrap().is_some(), "touched a stays");
        assert!(db.touch_image(&kb).unwrap().is_none(), "b was the lru victim");
        assert!(db.touch_image(&kc).unwrap().is_some());
        assert!(db.image_usage().unwrap() <= max);
        db.clear_images().unwrap();
        assert_eq!(db.image_usage().unwrap(), 0);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn read_and_todo_queue_roundtrip() {
        let home = tmp();
        let db = Db::open(&home).unwrap();
        db.set_read("ab32ee925d", true, 100, "manual").unwrap();
        db.set_read("ab32ee925d", false, 200, "auto").unwrap();
        let rows = db.outbox().unwrap();
        assert_eq!(rows.len(), 1, "read ops coalesce per id");
        let op = read_op_from_payload(&rows[0].payload).unwrap();
        assert!(!op.read && op.at == 200 && op.how == "auto");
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
        db.enqueue_todo(&TodoOp::Add { item: draft }).unwrap();
        db.enqueue_todo(&TodoOp::Status {
            id: "ab32ee925d".into(),
            status: "done".into(),
        })
        .unwrap();
        let todos = db.load_todos().unwrap();
        assert_eq!(todos.len(), 1);
        assert_eq!(todos[0].status, "done");
        assert!(todos[0].dirty);
        let todo_ops: Vec<_> = db.outbox().unwrap().into_iter().filter(|r| r.kind == "todo").collect();
        assert_eq!(todo_ops.len(), 2);
        let _ = std::fs::remove_dir_all(home);
    }

    fn ids(db: &Db) -> Vec<String> {
        db.load_feed_cards().unwrap().into_iter().map(|item| item.id).collect()
    }

    const TWICE: &str = r#"{"updated":"1","topics":{"t1":{"title":"专题","items":["copy0001","keep0001","other001"]}},"items":[
        {"id":"copy0001","date":"2026-12-24","title":"旧标题","type":"post","url":"https://twitter.com/a/status/7"},
        {"id":"keep0001","date":"2026-12-24","title":"标题","type":"post","url":"https://x.com/a/status/7?s=20","read":["sum","full"]},
        {"id":"other001","date":"2026-12-23","title":"另一篇","type":"post","url":"https://x.com/a/status/8"}]}"#;

    #[test]
    fn one_article_under_two_ids_is_listed_once_and_keeps_both_histories() {
        let home = tmp();
        let db = Db::open(&home).unwrap();
        db.set_read("copy0001", true, 100, "manual").unwrap();
        db.set_reader_pos("copy0001", "full", 360.0).unwrap();
        db.put_document("copy0001", "full", "副本正文").unwrap();
        db.put_document("copy0001", "sum", "副本摘要").unwrap();
        db.put_document("keep0001", "sum", "摘要").unwrap();
        db.upsert_feed_incremental(&parse_feed(TWICE).unwrap()).unwrap();
        assert_eq!(ids(&db), ["keep0001", "other001"]);
        assert_eq!(db.load_aliases().unwrap(), HashMap::from([("copy0001".into(), "keep0001".into())]));
        assert_eq!(db.load_topics().unwrap()[0].items, ["keep0001", "other001"]);

        // Reads resolve the alias without rewriting anything stored under it.
        let docs = db.load_documents_for("keep0001").unwrap();
        assert_eq!(docs[&("keep0001".into(), "sum".into())], "摘要");
        assert_eq!(docs[&("keep0001".into(), "full".into())], "副本正文");
        assert_eq!(db.reader_pos("keep0001", "full").unwrap(), Some(360.0));
        assert_eq!(db.search_ids("副本正文").unwrap(), ["keep0001"]);
        assert!(db.load_read().unwrap()["copy0001"].read);
        assert_eq!(db.outbox().unwrap()[0].entity, "copy0001");

        // Repeating the same feed changes nothing. Dropping either id keeps the article.
        let delta = db.upsert_feed_incremental(&parse_feed(TWICE).unwrap()).unwrap();
        assert_eq!((delta.added, delta.updated), (0, 0));
        let mut feed = parse_feed(TWICE).unwrap();
        feed.items.retain(|item| item.id != "keep0001");
        db.upsert_feed_incremental(&feed).unwrap();
        assert_eq!(ids(&db), ["copy0001", "other001"]);
        assert!(db.load_aliases().unwrap().is_empty());
        assert!(db.document("copy0001", "full").unwrap().is_some());
        drop(db);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn upgrading_an_old_library_folds_duplicates_and_preserves_user_state() {
        let home = tmp();
        let db = Db::open(&home).unwrap();
        db.upsert_feed_incremental(&parse_feed(TWICE).unwrap()).unwrap();
        db.set_read("copy0001", true, 100, "manual").unwrap();
        db.enqueue_todo(&TodoOp::Add {
            item: draft_from_item(&Item { id: "copy0001".into(), title: "旧".into(), ..Item::default() }),
        })
        .unwrap();
        db.set_reader_pos("copy0001", "sum", 42.0).unwrap();
        db.put_document("copy0001", "中文摘要", "旧库正文").unwrap();
        db.put_document("gone0001", "full", "孤立正文").unwrap();
        // Rebuild the layout of the previous release, with both rows visible.
        db.conn
            .execute_batch(
                "INSERT INTO items(id,date,title,kind,url,raw_json) VALUES('copy0001','2026-12-24','旧标题','post',
                   'https://twitter.com/a/status/7',
                   '{\"id\":\"copy0001\",\"date\":\"2026-12-24\",\"title\":\"旧标题\",\"type\":\"post\",\"url\":\"https://twitter.com/a/status/7\"}');
                 DROP TABLE item_alias; DROP TABLE item_left; PRAGMA user_version=5;",
            )
            .unwrap();
        drop(db);
        // Both windows may upgrade at once.
        let opened: Vec<_> = std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..4).map(|_| scope.spawn(|| Db::open(&home).map(|db| ids(&db)))).collect();
            jobs.into_iter().map(|job| job.join().unwrap().unwrap()).collect()
        });
        assert!(opened.iter().all(|ids| ids == &["keep0001", "other001"]), "{opened:?}");
        let db = Db::open(&home).unwrap();
        assert_eq!(db.user_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(db.load_documents_for("keep0001").unwrap()[&("keep0001".into(), "sum".into())], "旧库正文");
        assert_eq!(db.reader_pos("keep0001", "sum").unwrap(), Some(42.0));
        assert!(db.load_read().unwrap()["copy0001"].read);
        assert_eq!(db.load_todos().unwrap()[0].id, "copy0001");
        assert_eq!(db.outbox().unwrap().len(), 2);
        drop(db);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_failed_upgrade_leaves_the_old_library_unchanged() {
        let home = tmp();
        let db = Db::open(&home).unwrap();
        db.set_read("copy0001", true, 100, "manual").unwrap();
        // The new tables are created before the step that reads the items fails.
        db.conn
            .execute_batch(
                "DROP TABLE item_alias; DROP TABLE item_left; PRAGMA user_version=5;
                 ALTER TABLE items RENAME TO hidden;",
            )
            .unwrap();
        drop(db);
        assert!(Db::open(&home).is_err());
        let conn = Connection::open(home.join("feed.sqlite")).unwrap();
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, 5);
        let left: i64 = conn
            .query_row("SELECT count(*) FROM sqlite_master WHERE name='item_alias'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0, "no half of the upgrade remains");
        conn.execute_batch("ALTER TABLE hidden RENAME TO items;").unwrap();
        drop(conn);
        assert!(Db::open(&home).unwrap().load_read().unwrap()["copy0001"].read);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn bodies_of_departed_articles_expire_but_others_stay() {
        let home = tmp();
        let db = Db::open(&home).unwrap();
        db.upsert_feed_incremental(&parse_feed(TWICE).unwrap()).unwrap();
        for id in ["keep0001", "other001", "opinion1"] {
            db.put_document(id, "web", "正文").unwrap();
        }
        let mut feed = parse_feed(TWICE).unwrap();
        feed.items.retain(|item| item.id != "other001");
        db.upsert_feed_incremental(&feed).unwrap();
        assert!(db.document("other001", "web").unwrap().is_some());
        db.conn.execute("UPDATE item_left SET at=at-?1-1000", [LEFT_KEEP_MS]).unwrap();
        db.upsert_feed_incremental(&feed).unwrap();
        assert!(db.document("other001", "web").unwrap().is_none());
        for id in ["keep0001", "opinion1"] {
            assert!(db.document(id, "web").unwrap().is_some(), "{id}");
        }
        drop(db);
        let _ = std::fs::remove_dir_all(home);
    }

    fn revision(rev: usize) -> ParsedFeed {
        let items: Vec<_> = (0..400)
            .map(|i| serde_json::json!({"id":format!("item{i:04}"),"title":format!("{i}"),"category":rev.to_string()}))
            .collect();
        crate::model::parse_feed_value(&serde_json::json!({"updated":rev.to_string(),"items":items})).unwrap()
    }

    /// Not a test by itself: the next one runs it in a process that gets killed.
    #[test]
    fn crash_writer() {
        let Some(home) = std::env::var_os("DF_CRASH_HOME") else { return };
        let db = Db::open(Path::new(&home)).unwrap();
        for rev in 1..5000 {
            db.upsert_feed_incremental(&revision(rev)).unwrap();
            db.set_read("item0000", rev % 2 == 0, rev as i64, "manual").unwrap();
        }
    }

    #[test]
    fn killing_the_process_during_writes_never_leaves_a_mixed_library() {
        for round in 0..4 {
            let home = tmp();
            Db::open(&home).unwrap().upsert_feed_incremental(&revision(0)).unwrap();
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "store::tests::crash_writer"])
                .env("DF_CRASH_HOME", &home)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let moved = |db: &Db| db.meta("feed_updated").unwrap().is_some_and(|rev| rev != "0");
            let deadline = now_ms() + 20_000;
            while !moved(&Db::open(&home).unwrap()) && now_ms() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            std::thread::sleep(std::time::Duration::from_millis(17 * round));
            child.kill().unwrap();
            child.wait().unwrap();
            let db = Db::open(&home).unwrap();
            assert!(moved(&db), "the writer never started");
            let check: String = db.conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
            assert_eq!(check, "ok");
            let rev = db.meta("feed_updated").unwrap().unwrap();
            let cards = db.load_feed_cards().unwrap();
            assert_eq!(cards.len(), 400);
            assert!(cards.iter().all(|item| item.category == rev), "items from two revisions");
            // Local state and its upload are written together or not at all.
            for (id, rec) in db.load_read().unwrap() {
                let row = db.outbox().unwrap().into_iter().find(|row| row.entity == id).unwrap();
                assert_eq!(read_op_from_payload(&row.payload).unwrap().at, rec.at);
            }
            drop(db);
            let _ = std::fs::remove_dir_all(home);
        }
    }
}
