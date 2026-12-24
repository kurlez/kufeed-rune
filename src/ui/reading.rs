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
        }
    }
}

impl Reading {
    pub fn position_changed(&self, y: f32) -> bool {
        !self.saved.as_ref().is_some_and(|p| p.2 == y)
    }

    pub fn cancel(&mut self) {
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

pub(super) fn back_from_reader(s: &mut AppState, tx: &mut Tx) {
    persist_progress(s);
    s.reading.cancel();
    s.reader_loading = false;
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
    let keys = reader_tab_keys(s);
    let key = keys.get(s.reader_tab).map(String::as_str).unwrap_or("sum");
    [key, crate::model::tab_label(key)].iter().any(|tab| {
        s.docs
            .get(&(s.open_id.clone(), (*tab).into()))
            .is_some_and(|body| !body.trim().is_empty())
    })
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
    s.restore_y = (y > 0.0).then_some(y);
    s.last_progress_save = now_ms();
    tx.scroll_to_instant("reader-scroll", 0.0, y);
}

pub(super) fn switch_reader_tab(s: &mut AppState, next: usize, tx: &mut Tx) -> bool {
    if s.page != Page::Reader || next == s.reader_tab || next >= reader_tab_keys(s).len() {
        return false;
    }
    persist_progress(s);
    s.reader_tab = next;
    let db = (!s.demo).then(|| Db::open(&s.home).ok()).flatten();
    restore_position(s, tx, db.as_ref());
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
    s.open_id = id.to_string();
    s.selected_id = id.to_string();
    s.page = Page::Reader;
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
        if !s
            .docs
            .keys()
            .any(|(key, tab)| key == id && matches!(tab.as_str(), "full" | "web"))
        {
            if let Ok(docs) = db.load_documents_for(id) {
                s.docs.extend(docs);
            }
        }
    }
    let opinion = s
        .people
        .items
        .iter()
        .find(|it| it.id == id)
        .filter(|_| item_by_id(s, id).is_none());
    if let Some(it) = opinion.filter(|it| !it.gist.is_empty()) {
        s.docs
            .entry((id.into(), "sum".into()))
            .or_insert_with(|| format!("<p>{}</p>", it.gist));
    }
    if s.reading.resume_id == id {
        s.reader_tab = reader_tab_keys(s)
            .iter()
            .position(|key| key == &s.reading.resume_tab)
            .unwrap_or(0);
    }
    restore_position(s, tx, db.as_ref());
    if s.demo {
        return;
    }
    prepare_open_article(s);
}

/// When offline, use only the local documents and images. Re-run on
/// reconnection without re-opening the article or resetting its scroll offset.
pub(super) fn prepare_open_article(s: &mut AppState) {
    let images_ready = load_disk_images(s);
    if s.link == Link::Offline || s.reader_loading || s.reading.refreshing {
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
    let ready = |tab: &str| {
        s.docs
            .get(&(id.into(), tab.into()))
            .is_some_and(|b| !b.trim().is_empty())
    };
    let complete = item_by_id(s, id)
        .map(|it| &it.read_tabs)
        .filter(|tabs| !tabs.is_empty())
        .map(|tabs| tabs.iter().all(|tab| ready(&crate::model::canon_tab(tab))))
        .unwrap_or_else(|| ready("full") || ready("web"));
    let mut jobs = vec![];
    if !complete || !images_ready {
        jobs.push(id.to_owned());
        s.reader_loading = !complete;
    }
    if s.auto_precache {
        jobs.extend(s.reading.neighbors(id).into_iter().filter(|key| {
            item_by_id(s, key).is_some() && !s.docs.keys().any(|(cached, _)| cached == key)
        }));
    }
    request_reading_window(s, jobs);
}

// Keep the newest intent when rapidly paging through the library. At most
// two workers may be waiting on the network and only one job can be queued.
fn request_reading_window(s: &mut AppState, ids: Vec<String>) {
    if ids.is_empty() {
        return;
    }
    let Some(handle) = s.handle.clone() else {
        return;
    };
    if s.reading.workers >= 2 {
        s.reading.pending = Some(ids);
        return;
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
        let jar = CookieJar::load(&cookie_path(&home));
        if let (Ok(mut client), Ok(db)) = (Client::new(server, jar), Db::open(&home)) {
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
                    s.docs.extend(docs);
                    if id == s.open_id {
                        s.reader_loading = false;
                    }
                });
            };
            let (first, others) = ids.split_at(foreground);
            if let Some(id) = first.first().filter(|_| current()) {
                let _ = sync::open_article(&mut client, &db, id, image_max, |docs| ready(id, docs));
                handle.update(move |s, _| {
                    if active(s, token, session) {
                        s.reader_loading = false;
                        load_disk_images(s);
                    }
                });
            }
            sync::warm_articles(&mut client, &db, others, image_max, current, ready);
        }
        handle.update(move |s, _| {
            s.reading.workers -= 1;
            if active(s, token, session) {
                s.reader_loading = false;
            }
            if let Some(ids) = s.reading.pending.take() {
                request_reading_window(s, ids);
            }
        });
    });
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
        rt.update(|s, tx| {
            assert!(switch_reader_tab(s, 1, tx));
        });
        settle(&mut rt);
        assert!(rt.state.scroll_y < 1.0);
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
}
