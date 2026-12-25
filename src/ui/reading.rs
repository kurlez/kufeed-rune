//! A reading session keeps the order the user saw before auto-read or a
//! background sync changed the list. Only a small window of bodies stays hot.
use super::*;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

pub(super) struct Reading {
    pub origin: Page,
    pub order: Vec<String>,
    pub resume_id: String,
    pub resume_tab: String,
    pub resume_pct: u8,
    generation: Arc<AtomicU64>,
    workers: usize,
    pending: Option<Vec<String>>,
    pub refreshing: bool,
    saved: Option<(String, String, f32, u8)>,
    /// The open article, kept when a sync removes it from the list.
    pub open_item: Option<Item>,
    /// Why the open article has no body, and when to try again.
    pub error: String,
    pub retry_at: Option<i64>,
    retries: usize,
}

impl Default for Reading {
    fn default() -> Self {
        Self {
            origin: Page::Feed,
            order: Vec::new(),
            resume_id: String::new(),
            resume_tab: String::new(),
            resume_pct: 0,
            generation: Arc::default(),
            workers: 0,
            pending: None,
            refreshing: false,
            saved: None,
            open_item: None,
            error: String::new(),
            retry_at: None,
            retries: 0,
        }
    }
}

impl Reading {
    pub fn position_changed(&self, y: f32) -> bool {
        !self.saved.as_ref().is_some_and(|p| p.2 == y)
    }

    pub fn clear_retry(&mut self) {
        self.error.clear();
        self.retry_at = None;
        self.retries = 0;
    }

    pub fn cancel(&mut self) {
        self.clear_retry();
        self.pending = None;
        self.refreshing = false;
        self.generation.fetch_add(1, Ordering::Relaxed);
    }

    pub fn neighbors(&self, id: &str) -> Vec<String> {
        let Some(pos) = self.order.iter().position(|i| i == id) else {
            return Vec::new();
        };
        [Some(pos + 1), Some(pos + 2), pos.checked_sub(1)]
            .into_iter()
            .flatten()
            .filter_map(|n| self.order.get(n).cloned())
            .collect()
    }
}

pub(super) fn list_ids(s: &AppState) -> Vec<String> {
    match s.page {
        Page::Feed => visible_ids(s),
        Page::Todo => todo_ids(s),
        Page::Done | Page::Opinions => library::article_ids(s),
        Page::Topic => s
            .topics
            .iter()
            .find(|t| t.id == s.open_topic)
            .map(|t| t.items.clone())
            .unwrap_or_default(),
        _ => vec![],
    }
}

/// Leave the reader for another page but keep the article, so it can be resumed.
pub(super) fn park_reader(s: &mut AppState) {
    if s.page != Page::Reader {
        return;
    }
    persist_progress(s);
    s.reading.cancel();
    s.reader_parked = !s.open_id.is_empty();
    s.parked_tab = s.reader_tab;
}

pub(super) fn resume_reader(s: &mut AppState, tx: &mut Tx) -> bool {
    if !s.reader_parked || s.open_id.is_empty() || !s.signed_in {
        return false;
    }
    s.reader_parked = false;
    s.page = Page::Reader;
    let keys = reader_tab_keys(s);
    s.reader_tab = s.parked_tab.min(keys.len().saturating_sub(1));
    let db = (!s.demo).then(|| Db::open(&s.home).ok()).flatten();
    restore_position(s, tx, db.as_ref());
    prepare_open_article(s);
    true
}

pub(super) fn back_from_reader(s: &mut AppState, tx: &mut Tx) {
    persist_progress(s);
    s.reading.cancel();
    s.reader_loading = false;
    s.reader_parked = false;
    s.page = s.reading.origin;
    if s.page == Page::Feed {
        tx.scroll_to_instant("feed-scroll", 0.0, s.posters.scroll_y);
        let visible = visible_ids(s);
        if !visible.contains(&s.selected_id) {
            let ids: HashSet<_> = visible.iter().collect();
            let order = &s.reading.order;
            let start = order.iter().position(|i| i == &s.open_id).unwrap_or(0);
            s.selected_id = order[start..]
                .iter()
                .chain(order[..start].iter().rev())
                .find(|id| ids.contains(id))
                .cloned()
                .or_else(|| visible.first().cloned())
                .unwrap_or_default();
        }
    }
}

pub(super) fn has_active_body(s: &AppState) -> bool {
    tab_body(s, &active_tab(s)).is_some()
}

fn has_any_body(s: &AppState) -> bool {
    ["sum", "full", "web", "zh"].iter().any(|tab| tab_body(s, tab).is_some())
}

fn active_tab(s: &AppState) -> String {
    reader_tab_keys(s).into_iter().nth(s.reader_tab).unwrap_or_else(|| "sum".into())
}

/// The first version that can be read now.
fn first_readable(s: &AppState) -> usize {
    reader_tab_keys(s).iter().position(|tab| tab_body(s, tab).is_some()).unwrap_or(0)
}

/// Tabs appear as versions arrive and disappear when one cannot be fetched.
/// Keep showing the same version through such a change.
pub(super) fn keep_tab(s: &mut AppState, change: impl FnOnce(&mut AppState)) {
    if s.page != Page::Reader {
        return change(s);
    }
    let before = active_tab(s);
    change(s);
    let kept = reader_tab_keys(s).iter().position(|tab| *tab == before);
    s.reader_tab = kept.unwrap_or_else(|| first_readable(s));
    let now = active_tab(s);
    if now != before {
        // The offset belongs to the version that is no longer shown.
        s.reading.saved = None;
        s.scroll_y = 0.0;
        s.scroll_d = 0.0;
        s.restore_y = (!s.demo)
            .then(|| Db::open(&s.home).ok()?.reader_pos(&s.open_id, &now).ok()?)
            .flatten()
            .filter(|y| *y > 0.0);
    }
}

pub(super) fn merge_docs(s: &mut AppState, docs: HashMap<(String, String), String>) {
    keep_tab(s, |s| s.docs.extend(docs));
    if has_any_body(s) {
        s.reading.clear_retry();
    }
}

pub(super) fn load_open_docs(s: &mut AppState, db: &Db) {
    if let Ok(docs) = db.load_documents_for(&s.open_id) {
        merge_docs(s, docs);
    }
}

// Wait longer each time. A manual sync, a background sync and reopening the
// article all try again at once.
const RETRY_DELAYS: [i64; 3] = [11_000, 30_000, 60_000];

fn finish_loading(s: &mut AppState, error: Option<String>) {
    keep_tab(s, |s| s.reader_loading = false);
    if has_any_body(s) {
        s.reading.clear_retry();
        return;
    }
    s.reading.error = error.unwrap_or_default();
    // Nothing to wait for when the feed lists no version of this article.
    let expected = !advertised_tabs(s).is_empty();
    s.reading.retry_at = RETRY_DELAYS.get(s.reading.retries).filter(|_| expected).map(|delay| now_ms() + delay);
    s.reading.retries += 1;
}

pub(super) fn retry_if_due(s: &mut AppState, now: i64) -> bool {
    if s.page != Page::Reader || s.reader_loading || s.reading.refreshing || s.reading.retry_at.is_none_or(|at| at > now) {
        return false;
    }
    s.reading.retry_at = None;
    prepare_open_article(s);
    true
}

pub(super) fn persist_progress(s: &mut AppState) {
    if s.demo
        || s.page != Page::Reader
        || s.open_id.is_empty()
        || s.restore_y.is_some()
        || s.scroll_d <= 0.0
        || !has_active_body(s)
    {
        return;
    }
    let Some(tab) = reader_tab_keys(s).get(s.reader_tab).cloned() else {
        return;
    };
    let pct = (100.0 * s.scroll_y / s.scroll_d).clamp(0.0, 100.0) as u8;
    let position = (s.open_id.clone(), tab.clone(), s.scroll_y, pct);
    if s.reading.saved.as_ref() == Some(&position) {
        return;
    }
    let Ok(db) = Db::open(&s.home) else { return };
    if db.set_reader_pos(&s.open_id, &tab, s.scroll_y).is_err() {
        return;
    }

    // Don't replace a meaningful resume point just by glancing at a title.
    if (s.scroll_y > 0.0 || (s.reading.resume_id == s.open_id && s.reading.resume_tab == tab))
        && (s.reading.resume_id != s.open_id
            || s.reading.resume_tab != tab
            || s.reading.resume_pct != pct)
    {
        let resume = serde_json::json!([s.open_id, tab, pct]);
        if db.set_meta("resume_reader", &resume.to_string()).is_err() {
            return;
        }
        s.reading.resume_id.clone_from(&s.open_id);
        s.reading.resume_tab = tab;
        s.reading.resume_pct = pct;
    }
    s.reading.saved = Some(position);
}

fn restore_position(s: &mut AppState, tx: &mut Tx, db: Option<&Db>) {
    let keys = reader_tab_keys(s);
    let tab = keys.get(s.reader_tab).map(String::as_str).unwrap_or("sum");
    let y = db
        .and_then(|db| db.reader_pos(&s.open_id, tab).ok().flatten())
        .unwrap_or(0.0);
    s.reading.saved = None;
    s.toc_active.clear();
    s.scroll_y = y;
    s.scroll_d = 0.0;
    s.restore_ratio = None;
    s.restore_y = (y > 0.0).then_some(y);
    s.last_progress_save = now_ms();
    tx.scroll_to_instant("reader-scroll", 0.0, y);
}

pub(super) fn switch_reader_tab(s: &mut AppState, next: usize, tx: &mut Tx) -> bool {
    if s.page != Page::Reader || next == s.reader_tab || next >= reader_tab_keys(s).len() {
        return false;
    }
    persist_progress(s);
    let ratio = (s.scroll_d > 1.0).then(|| (s.scroll_y / s.scroll_d).clamp(0.0, 1.0));
    s.reader_tab = next;
    s.lang_translation_y = None;
    s.lang_original_y = None;
    let db = (!s.demo).then(|| Db::open(&s.home).ok()).flatten();
    restore_position(s, tx, db.as_ref());
    // A version opened for the first time continues at the same share of the
    // article, so switching between the summary, the translation and the page
    // does not throw the reader back to the top.
    if s.restore_y.is_none() {
        if let Some(ratio) = ratio.filter(|r| *r > 0.0) {
            s.restore_ratio = Some(ratio);
        }
    }
    true
}

pub(super) fn reader_step(s: &mut AppState, delta: i32, tx: &mut Tx) -> bool {
    let Some(pos) = s.reading.order.iter().position(|id| id == &s.open_id) else {
        return false;
    };
    let Some(next) = pos
        .checked_add_signed(delta as isize)
        .and_then(|n| s.reading.order.get(n))
        .cloned()
    else {
        return false;
    };
    open_article(s, &next, tx);
    true
}

pub(super) fn open_article(s: &mut AppState, id: &str, tx: &mut Tx) {
    if id.is_empty() || !s.signed_in {
        return;
    }
    if s.page == Page::Reader {
        persist_progress(s);
    } else {
        s.reading.origin = s.page;
        let mut ids = list_ids(s);
        let mut seen = HashSet::new();
        ids.retain(|id| seen.insert(id.clone()));
        if matches!(s.page, Page::Todo | Page::Topic) {
            let known: HashSet<_> = s.items.iter().map(|it| &it.id).collect();
            ids.retain(|id| known.contains(id));
        }
        if !ids.iter().any(|i| i == id) {
            ids.insert(0, id.to_string());
        }
        s.reading.order = ids;
    }
    s.reading.cancel();
    s.reader_loading = false;
    s.open_id = canonical(s, id).to_string();
    let id = &s.open_id.clone();
    s.reading.open_item = item_by_id(s, id).cloned();
    s.selected_id = id.to_string();
    s.page = Page::Reader;
    s.reader_parked = false;
    s.lang_translation_y = None;
    s.lang_original_y = None;
    s.reader_tab = 0;
    s.reader_opened_at = now_ms();
    s.comments_open = false;
    s.toc_open = false;
    s.reader_options_open = false;
    let neighbors = s.reading.neighbors(id);
    let db = (!s.demo).then(|| Db::open(&s.home).ok()).flatten();
    if let Some(db) = db.as_ref() {
        s.docs
            .retain(|(key, _), _| key == id || neighbors.contains(key));
        // The background queue may have saved more versions since the prefetch.
        if let Ok(docs) = db.load_documents_for(id) {
            s.docs.extend(docs);
        }
    }
    let opinion = s
        .people
        .items
        .iter()
        .find(|it| it.id == *id)
        .filter(|_| item_by_id(s, id).is_none());
    if let Some(it) = opinion.filter(|it| !it.gist.is_empty()) {
        s.docs
            .entry((id.into(), "sum".into()))
            .or_insert_with(|| format!("<p>{}</p>", it.gist));
    }
    s.reader_tab = first_readable(s);
    if s.reading.resume_id == *id {
        if let Some(tab) = reader_tab_keys(s).iter().position(|key| *key == s.reading.resume_tab) {
            s.reader_tab = tab;
        }
    }
    restore_position(s, tx, db.as_ref());
    if s.demo {
        return;
    }
    prepare_open_article(s);
}

fn needs_request(s: &AppState, complete: bool, images_ready: bool) -> bool {
    // Saved text is shown at once, and replaced if the server has revised it.
    let maybe_revised = || Db::open(&s.home).is_ok_and(|db| db.body_outdated(&s.open_id).unwrap_or(false));
    !complete || s.link != Link::Offline && (!images_ready || maybe_revised())
}

/// Load what the open article still lacks. Re-run on reconnection without
/// re-opening the article or resetting its scroll offset.
pub(super) fn prepare_open_article(s: &mut AppState) {
    let images_ready = load_disk_images(s);
    if s.reader_loading || s.reading.refreshing {
        return;
    }
    let open_id = s.open_id.clone();
    let id = open_id.as_str();
    if let Some(url) = s
        .people
        .items
        .iter()
        .find(|it| it.id == id)
        .filter(|_| item_by_id(s, id).is_none())
        .map(|it| it.url.clone())
    {
        if !s.docs.contains_key(&(id.into(), "web".into())) {
            fetch_people_article(s, id, &url);
        }
        return;
    }
    let complete = if advertised_tabs(s).is_empty() {
        tab_body(s, "full").is_some() || tab_body(s, "web").is_some()
    } else {
        missing_tabs(s).is_empty()
    };
    // One failed background request marks the app offline. That must not keep
    // the article the user is waiting for from being requested.
    let offline = s.link == Link::Offline;
    let mut jobs = vec![];
    if needs_request(s, complete, images_ready) {
        jobs.push(id.to_owned());
    }
    if s.auto_precache && !offline {
        jobs.extend(s.reading.neighbors(id).into_iter().filter(|key| {
            item_by_id(s, key).is_some() && !s.docs.keys().any(|(cached, _)| cached == key)
        }));
    }
    if request_reading_window(s, jobs) && !complete {
        keep_tab(s, |s| s.reader_loading = true);
    }
}

// Keep the newest intent when rapidly paging through the library. At most
// two workers may be waiting on the network and only one job can be queued.
fn request_reading_window(s: &mut AppState, ids: Vec<String>) -> bool {
    if ids.is_empty() {
        return false;
    }
    let Some(handle) = s.handle.clone() else {
        return false;
    };
    if s.reading.workers >= 2 {
        s.reading.pending = Some(ids);
        return true;
    }
    s.reading.workers += 1;
    let generation = s.reading.generation.clone();
    let token = generation.load(Ordering::Relaxed);
    let session = s.session_id;
    let home = s.home.clone();
    let server = s.server.clone();
    let image_max = s.image_max;
    let foreground = usize::from(ids[0] == s.open_id);
    std::thread::spawn(move || {
        let current = || generation.load(Ordering::Relaxed) == token;
        let result = guarded(|| {
            let jar = CookieJar::load(&cookie_path(&home));
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            let ready = |id: &str, docs: &HashMap<(String, String), String>| {
                if !current() {
                    return;
                }
                let docs = docs.clone();
                let id = id.to_owned();
                handle.update(move |s, _| {
                    if !active(s, token, session) {
                        return;
                    }
                    merge_docs(s, docs);
                    if canonical(s, &id) == s.open_id {
                        finish_loading(s, None);
                    }
                });
            };
            let (first, others) = ids.split_at(foreground);
            if let Some(id) = first.first().filter(|_| current()) {
                let error = sync::open_article(&mut client, &db, id, image_max, |docs| ready(id, docs)).err();
                handle.update(move |s, _| {
                    if active(s, token, session) {
                        if s.reader_loading {
                            finish_loading(s, error);
                        }
                        load_disk_images(s);
                    }
                });
            }
            sync::warm_articles(&mut client, &db, others, image_max, current, ready);
            Ok(())
        });
        handle.update(move |s, _| {
            s.reading.workers -= 1;
            if s.reader_loading && active(s, token, session) {
                finish_loading(s, result.err());
            }
            if let Some(ids) = s.reading.pending.take() {
                request_reading_window(s, ids);
            }
        });
    });
    true
}

fn active(s: &AppState, token: u64, session: u64) -> bool {
    s.signed_in
        && s.session_id == session
        && s.page == Page::Reader
        && s.reading.generation.load(Ordering::Relaxed) == token
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn reader_preserves_a_frozen_order_and_ignores_late_replies() {
        let mut s = AppState::blank();
        scene_feed(&mut s);
        let mut tx = Tx::default();
        let ids = visible_ids(&s);
        open_article(&mut s, &ids[1], &mut tx);
        let old = s.reading.generation.load(Ordering::Relaxed);
        assert_eq!(
            s.reading.neighbors(&ids[1]),
            [&ids[2], &ids[3], &ids[0]].map(Clone::clone)
        );
        set_read_local(&mut s, &ids[1], true, "auto");
        s.items.reverse();
        assert!(reader_step(&mut s, 1, &mut tx));
        assert_eq!(s.open_id, ids[2]);
        assert!(!active(&s, old, s.session_id));
        assert!(reader_step(&mut s, -1, &mut tx));
        assert_eq!(s.open_id, ids[1]);
        let live = s.reading.generation.load(Ordering::Relaxed);
        back_from_reader(&mut s, &mut tx);
        assert_eq!(s.page, Page::Feed);
        assert!(!active(&s, live, s.session_id));
        s.page = Page::Done;
        open_article(&mut s, &ids[1], &mut tx);
        back_from_reader(&mut s, &mut tx);
        assert_eq!(s.page, Page::Done);
    }

    #[test]
    fn logout_invalidates_reader_requests_and_keyboard_shortcuts() {
        let mut s = AppState::blank();
        scene_feed(&mut s);
        let mut tx = Tx::default();
        let id = s.selected_id.clone();
        open_article(&mut s, &id, &mut tx);
        let token = s.reading.generation.load(Ordering::Relaxed);
        let session = s.session_id;
        assert!(active(&s, token, session));
        end_session(&mut s);
        assert!(s.docs.is_empty());
        assert!(!active(&s, token, session));
        for command in [Command::Open, Command::FocusSearch, Command::View(1)] {
            assert!(!dispatch(&mut s, command, &mut tx));
        }
        open_article(&mut s, &id, &mut tx);
        assert_eq!(s.page, Page::Login);
    }

    #[test]
    fn empty_or_loading_articles_cannot_be_auto_read() {
        let mut s = AppState::blank();
        scene_feed(&mut s);
        let id = visible_ids(&s)[0].clone();
        open_article(&mut s, &id, &mut Tx::default());
        s.docs.clear();
        let later = s.reader_opened_at + 190_000;
        maybe_auto_read(&mut s, later);
        assert!(!s.read.get(&id).is_some_and(|r| r.read));
    }

    #[test]
    fn independent_tab_offsets_and_last_version_survive_reopening_offline() {
        let home =
            std::env::temp_dir().join(format!("df-positions-{}-{}", std::process::id(), now_ms()));
        let db = Db::open(&home).unwrap();
        let id = "abcd9876";
        let body = "<p>这是用来验证滚动位置恢复的测试段落。</p>".repeat(42);
        db.put_document(id, "sum", &body).unwrap();
        db.put_document(id, "full", &body.repeat(2)).unwrap();
        let state = || {
            let mut s = AppState::blank();
            s.signed_in = true;
            s.home.clone_from(&home);
            s.page = Page::Feed;
            s.auto_precache = false;
            reload_db(&mut s, &db);
            s.items.push(Item {
                id: id.into(),
                title: "测试文章".into(),
                read_tabs: vec!["sum".into(), "full".into()],
                ..Item::default()
            });
            s
        };
        let mut rt = Runtime::new(state(), view, (980.0, 680.0), Env::new(false, 1.0));
        let settle = |rt: &mut Runtime<AppState>| {
            for _ in 0..10 {
                rt.frame(0.016);
            }
        };
        rt.update(|s, tx| open_article(s, "abcd9876", tx));
        settle(&mut rt);
        assert!(!rt.state.reader_loading);
        rt.update(|s, tx| {
            assert!(dispatch(s, Command::PageScroll(1), tx));
        });
        settle(&mut rt);
        assert!(rt.state.scroll_y > 0.0);
        rt.update(|s, tx| {
            assert!(dispatch(s, Command::ArticleEnd, tx));
        });
        settle(&mut rt);
        assert!((rt.state.scroll_y - rt.state.scroll_d).abs() < 1.0);
        rt.update(|s, tx| {
            assert!(dispatch(s, Command::ArticleStart, tx));
        });
        settle(&mut rt);
        assert!(rt.state.scroll_y < 1.0);
        rt.update(|_, tx| tx.scroll_to_instant("reader-scroll", 0.0, 360.0));
        settle(&mut rt);
        assert!((rt.state.scroll_y - 360.0).abs() < 1.0);
        let ratio = rt.state.scroll_y / rt.state.scroll_d;
        rt.update(|s, tx| {
            assert!(switch_reader_tab(s, 1, tx));
        });
        settle(&mut rt);
        // The full text has never been opened, so it continues at the same share.
        assert!(rt.state.scroll_d > 1.0);
        assert!((rt.state.scroll_y / rt.state.scroll_d - ratio).abs() < 0.08);
        rt.update(|_, tx| tx.scroll_to_instant("reader-scroll", 0.0, 720.0));
        settle(&mut rt);
        rt.update(back_from_reader);
        settle(&mut rt);
        assert_eq!(db.reader_pos(id, "sum").unwrap(), Some(360.0));
        assert_eq!(db.reader_pos(id, "full").unwrap(), Some(720.0));
        drop(rt);
        let mut rt = Runtime::new(state(), view, (980.0, 680.0), Env::new(false, 1.0));
        rt.update(|s, tx| open_article(s, "abcd9876", tx));
        settle(&mut rt);
        assert_eq!(rt.state.reader_tab, 1);
        assert!((rt.state.scroll_y - 720.0).abs() < 1.0);
        rt.update(|s, tx| {
            assert!(switch_reader_tab(s, 0, tx));
        });
        settle(&mut rt);
        assert!((rt.state.scroll_y - 360.0).abs() < 1.0);
        drop(rt);
        drop(db);
        let _ = std::fs::remove_dir_all(home);
    }

    fn article(id: &str, tabs: &[&str]) -> Item {
        Item {
            id: id.into(),
            title: format!("标题 {id}"),
            read_tabs: tabs.iter().map(|tab| tab.to_string()).collect(),
            ..Item::default()
        }
    }

    // A signed-in library on disk, so opening an article reads real documents.
    fn library(name: &str, items: Vec<Item>) -> (AppState, Db) {
        let home = std::env::temp_dir().join(format!("df-{name}-{}-{}", std::process::id(), now_ms()));
        let db = Db::open(&home).unwrap();
        let mut s = AppState::blank();
        s.signed_in = true;
        s.home = home;
        s.page = Page::Feed;
        s.link = Link::Online;
        s.items = items;
        (s, db)
    }

    fn docs(id: &str, tab: &str) -> HashMap<(String, String), String> {
        HashMap::from([((id.to_owned(), tab.to_owned()), format!("<p>{tab} 正文</p>"))])
    }

    fn screen(s: AppState) -> (String, AppState) {
        let mut rt = Runtime::new(s, view, (1180.0, 760.0), Env::new(false, 1.0));
        for _ in 0..4 {
            rt.frame(0.016);
        }
        (rt.a11y_json(), rt.state)
    }

    #[test]
    fn an_article_with_one_of_two_versions_opens_on_the_one_it_has() {
        let (mut s, db) = library("partial", vec![article("a", &["sum", "full"])]);
        db.put_document("a", "full", "<p>完整译文</p>").unwrap();
        open_article(&mut s, "a", &mut Tx::default());
        assert_eq!(reader_tab_keys(&s), ["full"]);
        assert!(has_active_body(&s));
        let (shown, mut s) = screen(s);
        assert!(shown.contains("完整译文") && !shown.contains("还没同步到本地"));
        assert!(shown.contains("「中文摘要」暂时没有取到"), "the gap is still reported");

        // The missing version arrives while the user is reading.
        s.scroll_y = 40.0;
        merge_docs(&mut s, docs("a", "sum"));
        assert_eq!(reader_tab_keys(&s), ["sum", "full"]);
        assert_eq!((active_tab(&s).as_str(), s.scroll_y), ("full", 40.0));
        let (shown, s) = screen(s);
        assert!(shown.contains("完整译文") && !shown.contains("暂时没有取到"));
        let _ = std::fs::remove_dir_all(s.home);
    }

    #[test]
    fn a_complete_article_is_checked_again_after_a_new_catalog_and_keeps_its_place() {
        let (mut s, db) = library("revised", vec![article("a", &["full"])]);
        db.put_document("a", "full", "<p>旧译文</p>").unwrap();
        open_article(&mut s, "a", &mut Tx::default());
        assert!(!needs_request(&s, true, true));
        db.set_meta("catalog_changed_at", &(now_ms() + 1000).to_string()).unwrap();
        assert!(needs_request(&s, true, true));
        s.link = Link::Offline;
        assert!(!needs_request(&s, true, true));
        assert!(needs_request(&s, false, true), "an open without a body asks even when marked offline");

        s.scroll_y = 40.0;
        merge_docs(&mut s, HashMap::from([(("a".to_owned(), "full".to_owned()), "<p>新译文</p>".to_owned())]));
        assert_eq!((active_tab(&s).as_str(), s.scroll_y), ("full", 40.0));
        let (shown, s) = screen(s);
        assert!(shown.contains("新译文") && !shown.contains("旧译文"));
        let _ = std::fs::remove_dir_all(s.home);
    }

    #[test]
    fn loading_shows_the_requested_version_then_falls_back_to_what_arrived() {
        let (mut s, _db) = library("fallback", vec![article("a", &["sum", "full"])]);
        open_article(&mut s, "a", &mut Tx::default());
        keep_tab(&mut s, |s| s.reader_loading = true);
        assert_eq!((reader_tab_keys(&s).len(), active_tab(&s).as_str()), (2, "sum"));
        merge_docs(&mut s, docs("a", "full"));
        assert_eq!(active_tab(&s), "sum", "still loading");
        finish_loading(&mut s, Some("正文返回 503".into()));
        assert_eq!(active_tab(&s), "full");
        assert!(has_active_body(&s) && s.reading.retry_at.is_none() && s.reading.error.is_empty());
        let _ = std::fs::remove_dir_all(s.home);
    }

    #[test]
    fn an_article_without_a_body_explains_why_and_retries_with_growing_delays() {
        let (mut s, db) = library("retry", vec![article("a", &["full"]), article("b", &[])]);
        open_article(&mut s, "a", &mut Tx::default());
        for delay in RETRY_DELAYS {
            let now = now_ms();
            finish_loading(&mut s, Some("正文返回 503".into()));
            let at = s.reading.retry_at.unwrap();
            assert!((at - now - delay).abs() < 500);
            assert!(caching::next_deadline(&s, now).unwrap() <= at);
            assert!(!retry_if_due(&mut s, at - 1));
            assert!(retry_if_due(&mut s, at));
        }
        finish_loading(&mut s, Some("正文返回 503".into()));
        assert_eq!(s.reading.retry_at, None, "retries are bounded");
        let (shown, mut s) = screen(s);
        assert!(shown.contains("还没同步到本地") && shown.contains("正文返回 503"));

        // The background queue saves the body after all.
        db.put_document("a", "full", "<p>补到的正文</p>").unwrap();
        load_open_docs(&mut s, &db);
        assert!(s.reading.error.is_empty());
        let (shown, mut s) = screen(s);
        assert!(shown.contains("补到的正文") && !shown.contains("还没同步到本地"));

        open_article(&mut s, "b", &mut Tx::default());
        finish_loading(&mut s, Some("没有可缓存的阅读版".into()));
        assert_eq!(s.reading.retry_at, None, "no version is expected for this one");
        let _ = std::fs::remove_dir_all(s.home);
    }

    #[test]
    fn a_body_saved_after_the_prefetch_is_used_when_the_article_opens() {
        let (mut s, db) = library("prefetch", vec![article("a", &["sum", "full"]), article("b", &["sum", "web"])]);
        open_article(&mut s, "a", &mut Tx::default());
        merge_docs(&mut s, docs("b", "web"));
        db.put_document("b", "sum", "<p>稍后存入的摘要</p>").unwrap();
        assert!(reader_step(&mut s, 1, &mut Tx::default()));
        assert_eq!(reader_tab_keys(&s), ["sum", "web"]);
        let _ = std::fs::remove_dir_all(s.home);
    }

    #[test]
    fn an_open_duplicate_follows_the_article_it_was_merged_into() {
        let (mut s, db) =
            library("merge", vec![article("dup", &["full"]), article("next", &["sum"]), article("main", &["full"])]);
        db.put_document("dup", "full", "<p>旧记录的正文</p>").unwrap();
        open_article(&mut s, "dup", &mut Tx::default());
        s.reading.resume_id = "dup".into();
        s.scroll_y = 25.0;
        let mark = |at| ReadRec { read: true, at, how: "manual".into(), dirty: false };
        s.read.insert("dup".into(), mark(20));
        s.read.insert("main".into(), ReadRec { read: false, ..mark(10) });

        let aliases = HashMap::from([("dup".to_owned(), "main".to_owned())]);
        apply_items(&mut s, vec![article("next", &["sum"]), article("main", &["full"])], aliases);
        assert_eq!((s.open_id.as_str(), s.selected_id.as_str()), ("main", "main"));
        assert_eq!(s.reading.order, ["main", "next"], "listed once, in the order the user saw");
        assert_eq!(s.reading.resume_id, "main");
        assert!(has_active_body(&s), "the body moves with the article");
        assert_eq!(s.scroll_y, 25.0);
        assert!(s.read["main"].read, "the newest mark wins");
        assert!(reader_step(&mut s, 1, &mut Tx::default()));
        assert_eq!(s.open_id, "next");
        assert!(!reader_step(&mut s, 1, &mut Tx::default()), "the article does not come up again");
        let _ = std::fs::remove_dir_all(s.home);
    }

    #[test]
    fn an_open_article_dropped_by_a_sync_stays_readable() {
        let (mut s, db) = library("dropped", vec![article("a", &["full"]), article("b", &["full"])]);
        db.put_document("a", "full", "<p>仍可阅读</p>").unwrap();
        open_article(&mut s, "a", &mut Tx::default());
        apply_items(&mut s, vec![article("b", &["full"])], HashMap::new());
        let (shown, mut s) = screen(s);
        assert!(shown.contains("标题 a") && shown.contains("仍可阅读"));
        assert!(shown.contains("1 / 2"));
        back_from_reader(&mut s, &mut Tx::default());
        assert_eq!(visible_ids(&s), ["b"]);
        assert_eq!(s.selected_id, "b");
        let _ = std::fs::remove_dir_all(s.home);
    }

    #[test]
    fn switching_versions_keeps_the_place_and_language_jumps_stay_inside_the_article() {
        let (mut s, db) = library(
            "ratio",
            vec![article("bi", &["sum", "full"])],
        );
        let para = "<p>这一段用来把文章撑长，好检查切换版本时的位置。</p>".repeat(30);
        db.put_document("bi", "sum", &para).unwrap();
        db.put_document(
            "bi",
            "full",
            &format!("<h2 id=\"h-中文译文\">中文译文</h2>{para}<h2 id=\"h-原文\">原文</h2><p>The original paragraph stays after the translation.</p>{para}"),
        )
        .unwrap();
        s.role = "admin".into();
        let mut rt = Runtime::new(s, view, (1100.0, 720.0), Env::new(false, 1.0));
        let settle = |rt: &mut Runtime<AppState>| {
            for _ in 0..12 {
                rt.frame(0.016);
            }
        };
        rt.update(|s, tx| open_article(s, "bi", tx));
        settle(&mut rt);
        rt.update(|_, tx| tx.scroll_to_instant("reader-scroll", 0.0, 280.0));
        settle(&mut rt);
        let ratio = rt.state.scroll_y / rt.state.scroll_d;
        assert!(ratio > 0.05);
        rt.update(|s, tx| assert!(switch_reader_tab(s, 1, tx)));
        settle(&mut rt);
        assert_eq!(rt.state.reader_tab, 1);
        assert!((rt.state.scroll_y / rt.state.scroll_d - ratio).abs() < 0.12);
        rt.update(|_, tx| tx.scroll_to_instant("reader-scroll", 0.0, 0.0));
        settle(&mut rt);
        rt.update(|s, tx| assert!(toggle_language(s, tx)));
        settle(&mut rt);
        assert!(rt.state.scroll_y > 80.0, "T moves from the translation into the original");
        assert!(rt.state.reader_view_h > 1.0 && rt.state.scroll_d > 1.0);
        let measured = rt.state.lang_original_y.expect("the original heading is measured after layout");
        assert!((rt.state.scroll_y - measured).abs() < 3.0, "T lands on the measured original heading");
        let at_original = rt.state.scroll_y;
        rt.update(|s, tx| assert!(toggle_language(s, tx)));
        settle(&mut rt);
        assert!(rt.state.scroll_y + 40.0 < at_original, "T returns to the translation");
        let _ = std::fs::remove_dir_all(&rt.state.home);
    }

    #[test]
    fn leaving_the_reader_keeps_the_article_the_place_and_an_unsent_draft() {
        let (mut s, db) = library("park", vec![article("keep", &["sum", "full"])]);
        let body = "<p>离开阅读页之后还要回到同一段。</p>".repeat(36);
        db.put_document("keep", "sum", &body).unwrap();
        db.put_document("keep", "full", &body).unwrap();
        s.role = "admin".into();
        s.items[0].takeaway = "先记住这个角度".into();
        s.items[0].url = "https://example.test/keep".into();
        s.items[0].source = "blog".into();
        let mut rt = Runtime::new(s, view, (1100.0, 720.0), Env::new(false, 1.0));
        let settle = |rt: &mut Runtime<AppState>| {
            for _ in 0..12 {
                rt.frame(0.016);
            }
        };
        rt.update(|s, tx| open_article(s, "keep", tx));
        settle(&mut rt);
        rt.update(|s, tx| assert!(switch_reader_tab(s, 1, tx)));
        settle(&mut rt);
        rt.update(|_, tx| tx.scroll_to_instant("reader-scroll", 0.0, 220.0));
        settle(&mut rt);
        let place = rt.state.scroll_y;
        assert!(place > 40.0);
        rt.update(|s, _| {
            assert!(dispatch(s, Command::Compose, &mut Tx::default()));
            s.composer_angle = TextEdit::new("还没保存的角度");
            s.composer_open = false;
        });
        rt.update(|s, tx| assert!(dispatch(s, Command::View(1), tx)));
        settle(&mut rt);
        assert!(rt.state.reader_parked);
        assert_eq!(rt.state.page, Page::Feed);
        rt.update(|s, _| open_item_composer(s));
        assert_eq!(rt.state.composer_angle.text, "还没保存的角度");
        assert!(rt.state.composer_snaps[0].url.contains("example.test"));
        rt.update(|s, _| s.composer_open = false);
        rt.update(|s, tx| assert!(dispatch(s, Command::Resume, tx)));
        settle(&mut rt);
        assert_eq!(rt.state.page, Page::Reader);
        assert_eq!(rt.state.open_id, "keep");
        assert_eq!(rt.state.reader_tab, 1);
        assert!((rt.state.scroll_y - place).abs() < 2.0);
        rt.state.creator.ideas.push(crate::creator::Idea {
            item_ids: vec!["keep".into()],
            status: "pooled".into(),
            ..crate::creator::Idea::default()
        });
        assert_eq!(creator_mark(&rt.state, "keep"), Some("已有思路"));
        rt.update(|s, _| open_composer_for(s, "keep"));
        assert!(rt.state.composer_open);
        assert_eq!(rt.state.composer_snaps[0].id, "keep");
        let _ = std::fs::remove_dir_all(&rt.state.home);
    }

    #[test]
    fn a_panicking_worker_reports_an_error_instead_of_stopping() {
        assert_eq!(guarded(|| Ok(1)), Ok(1));
        assert!(guarded::<()>(|| panic!("test")).is_err());
    }
}
