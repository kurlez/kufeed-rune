//! Background jobs are tied to the open library. Local edits use the outbox
//! directly so a bookmark never needs to reload the entire recommendation feed.
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Jobs {
    canceled: Arc<AtomicBool>,
    pub upload_after: Option<i64>,
    pub uploading: bool,
    pub last_cache: String,
    hint: Option<(String, i64)>,
    warming: Option<String>,
    recent: std::collections::VecDeque<(String, i64)>,
}

impl Drop for Jobs {
    fn drop(&mut self) {
        self.canceled.store(true, Ordering::Release);
    }
}

impl Jobs {
    pub fn edited(&mut self) {
        self.upload_after = Some(now_ms() + 1500);
    }

    fn due(&self, now: i64) -> bool {
        !self.uploading && self.upload_after.is_some_and(|stamp| stamp <= now)
    }
}

const DWELL_MS: i64 = 280;

// A single delayed hint handles both pointer hover and keyboard selection.
// Passing over cards never spawns a worker per event.
pub(super) fn hint(s: &mut AppState, id: &str, inside: bool, tx: &mut Tx) {
    if !inside {
        if s.jobs.hint.as_ref().is_some_and(|(key, _)| key == id) {
            s.jobs.hint = None;
        }
        return;
    }
    s.jobs.hint = None;
    let now = now_ms();
    if s.demo
        || !s.auto_precache
        || !s.signed_in
        || s.link != Link::Online
        || s.page != Page::Feed
        || s.jobs.warming.as_deref() == Some(id)
        || s.jobs
            .recent
            .iter()
            .any(|(key, at)| key == id && now - at < 30_000)
        || s.docs.keys().any(|(key, _)| key == id)
    {
        return;
    }
    s.jobs.hint = Some((id.to_owned(), now + DWELL_MS));
    tx.wake_after(Duration::from_millis(DWELL_MS as u64));
}

fn warm_hint(s: &mut AppState, now: i64) {
    if s.page != Page::Feed
        || s.link != Link::Online
        || !s.auto_precache
        || s.pending_external.is_some()
        || navigation::overlay_open(s)
    {
        s.jobs.hint = None;
        return;
    }
    if s.jobs.warming.is_some() || !s.jobs.hint.as_ref().is_some_and(|(_, time)| *time <= now) {
        return;
    }
    let Some((id, _)) = s.jobs.hint.take() else {
        return;
    };
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let session = s.session_id;
    let home = s.home.clone();
    let server = s.server.clone();
    let canceled = s.jobs.canceled.clone();
    let image_max = s.image_max;
    s.jobs.warming = Some(id.clone());
    std::thread::spawn(move || {
        let _ = guarded(|| {
            let jar = CookieJar::load(&cookie_path(&home));
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            sync::warm_articles(
                &mut client,
                &db,
                std::slice::from_ref(&id),
                image_max,
                || !canceled.load(Ordering::Acquire),
                |_, _| {},
            );
            Ok(())
        });
        handle.update(move |s, tx| {
            if s.session_id != session {
                return;
            }
            s.jobs.warming = None;
            s.jobs.recent.push_front((id, now_ms()));
            s.jobs.recent.truncate(24);
            if let Some((_, at)) = s.jobs.hint.as_ref() {
                tx.wake_after(Duration::from_millis((*at - now_ms()).max(0) as u64));
            }
            tx.live_only();
        });
    });
}

pub(super) fn poll_updates(s: &mut AppState) -> bool {
    let now = now_ms();
    if s.signed_in && reading::retry_if_due(s, now) {
        return true;
    }
    if !s.signed_in || s.syncing || s.jobs.uploading {
        return false;
    }
    if !s.caching && now - s.last_sync_try >= sync_interval(s.link) {
        start_sync(s, false);
        return true;
    }
    warm_hint(s, now);
    if s.link != Link::Online || !s.jobs.due(now) {
        return false;
    }
    let Some(handle) = s.handle.clone() else {
        return false;
    };
    s.jobs.uploading = true;
    s.jobs.upload_after = None;
    let home = s.home.clone();
    let server = s.server.clone();
    let session = s.session_id;
    let canceled = s.jobs.canceled.clone();
    std::thread::spawn(move || {
        let result = guarded(|| {
            let jar = CookieJar::load(&cookie_path(&home));
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            if canceled.load(Ordering::Acquire) {
                return Ok(0);
            }
            sync::flush_outbox(&mut client, &db)
        });
        handle.update(move |s, _| {
            if s.session_id != session || !s.signed_in {
                return;
            }
            s.jobs.uploading = false;
            match result {
                Ok(n) if n > 0 => {
                    // Re-read only the small user-state tables. A newer local
                    // edit may have arrived while the last request was running.
                    if let Ok(db) = Db::open(&s.home) {
                        if let Ok(read) = db.load_read() {
                            s.read = read;
                            merge_reads(s);
                        }
                        if let Ok(todos) = db.load_todos() {
                            s.todos = todos;
                        }
                        if let Ok(progress) = db.load_progress() {
                            s.progress = progress;
                        }
                        if s.page == Page::Feed {
                            ensure_selection(s);
                        }
                    }
                }
                Err(_) => {
                    s.link = Link::Offline;
                    s.status = "更改已保存在本地，稍后重试".into();
                    s.last_sync_try = now_ms();
                }
                _ => {}
            }
        });
    });
    true
}

pub(super) fn start_reader_sync(s: &mut AppState) {
    let mut prefer = visible_ids(s);
    if !s.open_id.is_empty() {
        prefer.insert(0, s.open_id.clone());
    }
    start_reading_cache(s, prefer, s.items.len().max(1), true);
}

pub(super) fn start_reading_cache(
    s: &mut AppState,
    prefer: Vec<String>,
    limit: usize,
    refresh: bool,
) {
    if s.demo || headless_capture() || !s.signed_in || s.caching || s.syncing || limit == 0 {
        return;
    }
    let Some(handle) = s.handle.clone() else {
        return;
    };
    s.caching = true;
    s.cache_done = 0;
    s.cache_total = limit;
    let label = if refresh {
        "同步阅读版"
    } else {
        "缓存正文"
    };
    s.status = format!("{label} 0/{limit}");
    let home = s.home.clone();
    let server = s.server.clone();
    let image_max = s.image_max;
    let session = s.session_id;
    let canceled = s.jobs.canceled.clone();
    std::thread::spawn(move || {
        let result = guarded(|| {
            let jar = CookieJar::load(&cookie_path(&home));
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            if refresh {
                sync::refresh_reader_catalog(&mut client, &db)?;
            }
            let mut last = Instant::now();
            sync::precache_until(
                &mut client,
                &db,
                &prefer,
                limit,
                image_max,
                |done, total, id| {
                    if canceled.load(Ordering::Acquire) {
                        return false;
                    }
                    if id.is_empty() || last.elapsed() >= Duration::from_millis(150) {
                        last = Instant::now();
                        handle.update(move |s, _| {
                            if s.session_id != session || !s.signed_in {
                                return;
                            }
                            s.cache_done = done;
                            s.cache_total = total;
                            s.status = format!("{label} {done}/{total}");
                            // Show the open article as soon as the queue saves it.
                            if s.page == Page::Reader && !reading::has_active_body(s) {
                                if let Ok(db) = Db::open(&s.home) {
                                    reading::load_open_docs(s, &db);
                                }
                            }
                        });
                    }
                    true
                },
            )
        });
        handle.update(move |s, _| {
            if s.session_id != session || !s.signed_in {
                return;
            }
            s.caching = false;
            match result {
                Ok(done) => {
                    s.cache_done = done;
                    s.status = format!("{label}完成 {done}/{}", s.cache_total);
                    if let Ok(db) = Db::open(&s.home) {
                        if s.page == Page::Reader {
                            reading::load_open_docs(s, &db);
                        }
                        s.image_usage = db.image_usage().unwrap_or(s.image_usage);
                    }
                    load_disk_images(s);
                }
                Err(err) => s.status = format!("{label}未完成，{err}"),
            }
            s.jobs.last_cache.clone_from(&s.status);
            if refresh || s.cache_done != s.cache_total {
                s.toast.clone_from(&s.status);
                s.toast_until = now_ms() + 3200;
            }
        });
    });
}

/// A worker that panics must still report back. Otherwise its busy flag stays
/// set and the same work can never start again.
pub(super) fn guarded<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|_| Err("内部错误，请重试".into()))
}

fn sync_interval(link: Link) -> i64 {
    if link == Link::Offline {
        30_000
    } else {
        300_000
    }
}

// An idle Rune window does not draw frames. Only wake when the next task
// becomes due, including an edit made immediately before leaving the desk.
pub(super) fn next_deadline(s: &AppState, now: i64) -> Option<i64> {
    let mut next = (!s.toast.is_empty()).then_some(s.toast_until);
    let mut schedule = |t: i64| next = Some(next.map_or(t, |n| n.min(t)));
    if s.signed_in && !s.syncing && !s.jobs.uploading {
        if s.jobs.warming.is_none() {
            if let Some((_, at)) = s.jobs.hint.as_ref() {
                schedule(*at);
            }
        }
        if !s.caching {
            schedule(s.last_sync_try + sync_interval(s.link));
        }
        if let (Link::Online, Some(when)) = (s.link, s.jobs.upload_after) {
            schedule(when);
        }
    }
    if let Some(at) = s.reading.retry_at.filter(|_| s.signed_in && s.page == Page::Reader && !s.reader_loading) {
        schedule(at);
    }
    if s.page == Page::Reader && !s.reader_loading && s.restore_y.is_none() {
        if s.scroll_d > 0.0 && s.reading.position_changed(s.scroll_y) {
            schedule(s.last_progress_save + 1500);
        }
        if !s.read.get(&s.open_id).is_some_and(|r| r.read) {
            let bottom = s.scroll_d > 0.0 && s.scroll_y + 24.0 >= s.scroll_d;
            let deadline = s.reader_opened_at + if bottom { 15_000 } else { 180_000 };
            if deadline > now {
                schedule(deadline);
            }
        }
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_cards_coalesces_and_canceling_or_disabling_removes_the_hint() {
        let mut s = AppState::blank();
        s.link = Link::Online;
        s.page = Page::Feed;
        s.signed_in = true;
        let mut tx = Tx::default();
        hint(&mut s, "first", true, &mut tx);
        hint(&mut s, "second", true, &mut tx);
        hint(&mut s, "first", false, &mut tx);
        let (id, at) = s.jobs.hint.clone().unwrap();
        assert_eq!(id, "second");
        warm_hint(&mut s, at - 1);
        assert!(s.jobs.hint.is_some() && s.jobs.warming.is_none());
        hint(&mut s, "second", false, &mut tx);
        assert!(s.jobs.hint.is_none());
        s.auto_precache = false;
        hint(&mut s, "first", true, &mut tx);
        assert!(s.jobs.hint.is_none());
    }

    #[test]
    fn a_single_wakeup_is_scheduled_for_pending_changes_and_offline_recovery() {
        let mut s = AppState::blank();
        let now = now_ms();
        assert_eq!(next_deadline(&s, now), None);
        s.signed_in = true;
        s.last_sync_try = now;
        assert_eq!(next_deadline(&s, now), Some(now + 30_000));
        s.link = Link::Online;
        assert_eq!(next_deadline(&s, now), Some(now + 300_000));
        s.jobs.edited();
        let when = s.jobs.upload_after.unwrap();
        assert!(!s.jobs.due(when - 1));
        assert!(s.jobs.due(when));
        assert_eq!(next_deadline(&s, now), Some(when));
        s.caching = true;
        assert_eq!(next_deadline(&s, now), Some(when));
        s.jobs.uploading = true;
        assert_eq!(next_deadline(&s, now), None);
        let cancel = s.jobs.canceled.clone();
        end_session(&mut s);
        assert!(cancel.load(Ordering::Acquire));
        assert_eq!(next_deadline(&s, now), None);
    }
}
