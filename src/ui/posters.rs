use super::*;
use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

const RESIDENT_LIMIT: usize = 72;

#[derive(Default)]
pub(super) struct Posters {
    pub(super) scroll_y: f32,
    ids: Vec<String>,
    urls: Vec<String>,
    pub(super) revision: Arc<AtomicUsize>,
    busy: bool,
    last_try: i64,
    last_online_sync: i64,
    resident: VecDeque<String>,
}

impl Drop for Posters {
    fn drop(&mut self) {
        self.revision.fetch_add(1, Ordering::Relaxed);
    }
}

impl Posters {
    fn request(&mut self, ids: Vec<String>, urls: Vec<String>, online_sync: i64) -> bool {
        self.ids = ids;
        // A successful sync may have refreshed the saved credentials. Allow one
        // retry for missing covers, including a fetch still using the old jar.
        let retry = online_sync != 0 && online_sync != self.last_online_sync;
        if retry {
            self.last_online_sync = online_sync;
        }
        if !retry && self.urls == urls && (self.busy || now_ms() - self.last_try < 30_000) {
            return false;
        }
        self.urls = urls;
        self.revision.fetch_add(1, Ordering::Relaxed);
        !self.busy
    }
}

/// Rune reports a stationary viewport again when its virtual row keys change.
/// Include both cards so replacing only the right column also refreshes covers.
pub(super) fn row_key(entries: &[FeedEntry], row: usize) -> String {
    let left = entries[2 * row].key();
    match entries.get(2 * row + 1) {
        Some(right) => format!("{}:{left}{}", left.len(), right.key()),
        None => left,
    }
}

/// A sync may change URLs without changing article IDs. Until the first layout
/// there is no window to refresh: it may be filtered or contain grouped topics.
pub(super) fn refresh(s: &mut AppState) {
    if !s.posters.ids.is_empty() {
        warm_posters(s, s.posters.ids.clone());
    }
}

fn poster_urls(s: &AppState, ids: &[String]) -> Vec<String> {
    let mut targets: HashMap<_, _> = ids.iter().enumerate().map(|(i, id)| (id, i)).collect();
    let mut paths = vec![None; ids.len()];
    for item in &s.items {
        if let Some(i) = targets.remove(&item.id) {
            paths[i] = item.media_path().map(|path| absolute_url(&s.server, path));
        }
        if targets.is_empty() {
            break;
        }
    }
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .flatten()
        .filter(|url| seen.insert(url.clone()))
        .collect()
}

/// Keep only the latest request while a batch is in flight. This also ensures
/// repeated layout notifications cannot spawn a thread for every scroll tick.
pub(super) fn warm_posters(s: &mut AppState, mut ids: Vec<String>) {
    if s.demo || !s.signed_in {
        return;
    }
    ids.truncate(RESIDENT_LIMIT);
    let urls = poster_urls(s, &ids);
    let online_sync = if s.link == Link::Online {
        s.last_sync_try
    } else {
        0
    };
    if s.posters.request(ids, urls, online_sync) {
        run(s);
    }
}

fn run(s: &mut AppState) {
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let state = &mut s.posters;
    state.last_try = now_ms();
    let urls: Vec<_> = state
        .urls
        .iter()
        .filter(|url| !s.images.contains_key(*url))
        .cloned()
        .collect();
    if urls.is_empty() || !s.signed_in {
        return;
    }
    state.busy = true;
    let revision = state.revision.clone();
    let token = revision.load(Ordering::Relaxed);
    let home = s.home.clone();
    let server = s.server.clone();
    let max = s.image_max;
    let online = s.link != Link::Offline;
    std::thread::spawn(move || {
        let current = || revision.load(Ordering::Relaxed) == token;
        if let Ok(db) = Db::open(&home) {
            let read = |urls: &[String]| {
                let mut loaded = Vec::new();
                let mut missing = Vec::new();
                for url in urls {
                    if !current() {
                        break;
                    }
                    let key = fnv_key(url);
                    let bytes = db
                        .touch_image(&key)
                        .ok()
                        .flatten()
                        .and_then(|file| std::fs::read(file).ok());
                    if let Some(bytes) = bytes {
                        loaded.push((url.clone(), bytes));
                    } else {
                        missing.push(url.clone());
                    }
                }
                if !loaded.is_empty() {
                    let home = home.clone();
                    let server = server.clone();
                    let revision = revision.clone();
                    handle.update(move |s, _| {
                        if s.home == home
                            && s.server == server
                            && s.signed_in
                            && Arc::ptr_eq(&s.posters.revision, &revision)
                        {
                            display(s, loaded);
                        }
                    });
                }
                missing
            };

            // Paint cached covers before waiting on any network request.
            let missing = read(&urls);
            if online && !missing.is_empty() && current() {
                let jar = CookieJar::load(&cookie_path(&home));
                if !jar.is_empty() {
                    if let Ok(client) = Client::new(&server, jar) {
                        for batch in missing.chunks(6) {
                            if !current() {
                                break;
                            }
                            sync::warm_poster_urls(&client, &db, batch, max);
                            read(batch);
                        }
                    }
                }
            }
        }
        handle.update(move |s, _| {
            if Arc::ptr_eq(&s.posters.revision, &revision) {
                s.posters.busy = false;
                if revision.load(Ordering::Relaxed) != token {
                    run(s);
                }
            }
        });
    });
}

fn display(s: &mut AppState, loaded: Vec<(String, Vec<u8>)>) {
    let Some(cache) = s.cache.as_ref() else {
        return;
    };
    for (url, bytes) in loaded {
        if s.posters.urls.contains(&url) && !s.images.contains_key(&url) {
            s.posters.resident.retain(|key| key != &url);
            s.posters.resident.push_back(url.clone());
            s.images.insert(url, cache.load(bytes));
        }
    }
    // Keep recently viewed covers for scrolling back without pinning a large
    // library of decoded bitmaps for the lifetime of the application.
    while s.posters.resident.len() > RESIDENT_LIMIT {
        let Some(url) = s.posters.resident.pop_front() else {
            break;
        };
        if s.posters.urls.contains(&url) {
            s.posters.resident.push_back(url);
        } else {
            s.images.remove(&url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn card(id: &str, source: &str) -> Item {
        Item {
            id: id.into(),
            title: id.into(),
            poster: format!("covers/{id}.png"),
            source: source.into(),
            ..Item::default()
        }
    }

    #[test]
    fn login_and_stationary_filter_changes_warm_the_displayed_columns() {
        // No app handle: exercise the real virtual list without starting I/O.
        let mut rt = Runtime::new(
            AppState::blank(),
            view,
            (1180.0, 760.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        rt.update(|s, _| {
            s.signed_in = true;
            s.page = Page::Feed;
            s.link = Link::Syncing;
        });
        rt.frame(0.016);
        assert!(rt.state.posters.ids.is_empty());
        rt.update(|s, _| {
            s.source = "links".into();
            s.items = vec![
                card("hidden", "other"),
                card("left", "links"),
                card("right", "links"),
            ];
            load_disk_images(s);
            assert!(s.posters.ids.is_empty());
        });
        rt.frame(0.032);
        assert_eq!(rt.state.posters.ids, ["left", "right"]);
        rt.update(|s, _| s.items[2] = card("replacement", "links"));
        rt.frame(0.048);
        assert_eq!(rt.state.posters.ids, ["left", "replacement"]);
        rt.update(|s, _| s.search = TextEdit::new("left"));
        rt.frame(0.064);
        assert_eq!(rt.state.posters.ids, ["left"]);
        rt.update(|s, _| s.source = "other".into());
        rt.frame(0.080);
        assert!(rt.state.posters.ids.is_empty());
        assert!(rt.state.posters.urls.is_empty());
    }

    #[test]
    fn sync_retries_missing_urls_once_and_updates_changed_cover_paths() {
        let mut s = AppState::blank();
        s.signed_in = true;
        s.items = vec![card("one", "links")];
        warm_posters(&mut s, vec!["one".into()]);
        s.posters.busy = true;
        s.posters.last_try = now_ms();
        let revision = s.posters.revision.clone();
        let token = revision.load(Ordering::Relaxed);
        refresh(&mut s);
        assert_eq!(revision.load(Ordering::Relaxed), token);
        s.link = Link::Online;
        s.last_sync_try = now_ms();
        refresh(&mut s);
        assert_eq!(revision.load(Ordering::Relaxed), token + 1);
        s.posters.busy = false;
        refresh(&mut s);
        assert_eq!(revision.load(Ordering::Relaxed), token + 1);
        s.items[0].poster = "covers/new.png".into();
        refresh(&mut s);
        assert_eq!(s.posters.urls, [absolute_url(&s.server, "covers/new.png")]);
    }

    #[test]
    fn deep_feed_reader_return_preserves_the_visible_cards() {
        let mut s = AppState::blank();
        s.signed_in = true;
        s.page = Page::Feed;
        s.items = (0..200)
            .map(|i| card(&format!("item{i}"), "links"))
            .collect();
        let mut rt = Runtime::new(s, view, (1180.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.update(|_, tx| tx.scroll_to_instant("feed-scroll", 0.0, 4500.0));
        for _ in 0..24 {
            rt.frame(0.016);
        }
        let row = rt.state.posters.ids[..2].to_vec();
        assert_ne!(row[0], "item0");
        let open = row[1].clone();
        let key = format!("feed-{open}");
        let before = rt.find(&key).unwrap();
        rt.update(move |s, tx| {
            // The demo reader keeps this navigation test independent of the DB.
            s.demo = true;
            open_article(s, &open, tx);
        });
        rt.frame(0.016);
        assert_eq!(rt.state.page, Page::Reader);
        for _ in 0..24 {
            rt.frame(0.016);
        }
        rt.update(|s, tx| {
            assert!(dispatch(s, Command::Escape, tx));
            s.demo = false;
        });
        for _ in 0..24 {
            rt.frame(0.016);
        }
        assert_eq!(rt.state.page, Page::Feed);
        assert_eq!(before, rt.find(&key).unwrap());
        assert_eq!(&rt.state.posters.ids[..2], row.as_slice());
    }

    #[test]
    fn deep_scroll_resolves_only_requested_covers_in_order() {
        let mut s = AppState::blank();
        s.items = (0..1000)
            .map(|i| Item {
                id: format!("item{i}"),
                poster: format!("covers/{i}.png"),
                ..Item::default()
            })
            .collect();
        s.items[901].thumb = "covers/777.png".into();
        let ids = [
            "item777".into(),
            "item200".into(),
            "unavailable".into(),
            "item901".into(),
        ];
        assert_eq!(
            poster_urls(&s, &ids),
            [
                absolute_url(&s.server, "covers/777.png"),
                absolute_url(&s.server, "covers/200.png"),
            ]
        );
        s.page = Page::Reader;
        s.open_id = "item777".into();
        s.docs.insert(
            (s.open_id.clone(), "full".into()),
            "<img data-k='pic'>".into(),
        );
        s.docs
            .insert((s.open_id.clone(), "web".into()), "![图](img:pic)".into());
        s.docs.insert(
            ("item200".into(), "sum".into()),
            "<img data-k='other'>".into(),
        );
        assert_eq!(
            image_requests(&s),
            HashMap::from([("img:pic".into(), "img:pic".into())])
        );
    }

    #[test]
    fn scrolling_during_a_fetch_coalesces_to_the_latest_window() {
        let mut state = Posters::default();
        assert!(state.request(vec!["a".into()], vec!["a.png".into()], 0));
        state.busy = true;
        let token = state.revision.load(Ordering::Relaxed);
        assert!(!state.request(vec!["a".into()], vec!["a.png".into()], 0));
        assert_eq!(state.revision.load(Ordering::Relaxed), token);
        assert!(!state.request(vec!["b".into()], vec!["b.png".into()], 0));
        assert!(!state.request(vec!["c".into()], vec!["c.png".into()], 0));
        assert_ne!(state.revision.load(Ordering::Relaxed), token);
        assert_eq!(state.ids, ["c"]);
        assert_eq!(state.urls, ["c.png"]);
    }

    #[test]
    fn ending_a_session_cancels_outstanding_image_loads() {
        let mut s = AppState::blank();
        s.posters.ids.push("old".into());
        s.loading_images.insert("img:test".into());
        s.reader_images.insert("img:test".into());
        let revision = s.posters.revision.clone();
        let token = revision.load(Ordering::Relaxed);
        end_session(&mut s);
        assert_ne!(revision.load(Ordering::Relaxed), token);
        assert!(!Arc::ptr_eq(&revision, &s.posters.revision));
        assert!(s.loading_images.is_empty() && s.reader_images.is_empty());
        assert!(s.posters.ids.is_empty());
    }
}
