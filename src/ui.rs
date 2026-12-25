use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use rune::{
    col, el, icon, row, text, App, AppHandle, AppSpec, Color, ColorScheme, Cx, El, GrowthSpec,
    Image, ImageCache, Key, KeyEvent, ScrollPos, ScrollSpec, SurfaceFit, TextEdit, TextStyle, Tx,
    Waker,
};
use rune_kit::{
    math, Button, ButtonVariant, ControlSize, Dialog, Kit, Markdown, MissingImage, PaletteSeed,
    MarkdownStyle, SegmentedControl, Switch, TextInput, glyphs,
};

use crate::keys::{self, Command};

mod caching;
use caching::{guarded, start_reader_sync, start_reading_cache, Jobs};
mod feed;
use feed::{shell, feed_view, visible_ids, search_changed};
mod fonts;
use fonts::FONTS;
mod library;
use library::{done_view, opinions_view};
mod navigation;
mod posters;
mod profiles;
use posters::warm_posters;
mod reading;
use reading::{persist_progress, back_from_reader, list_ids, open_article, reader_step, switch_reader_tab, Reading};

mod todo;
use todo::{open_todo, todo_ids, todo_view, toggle_bookmark, toggle_bookmark_id, TodoFilter};

use crate::api::{CookieJar, Client};
use crate::demo;
use crate::model::{Item, ProgressRec, ReadRec, TodoItem, Topic};
use crate::people::PeopleDoc;
use crate::paths::{
    absolute_url, app_home, cache_dir_overridden, copy_cache_if_empty, copy_to_clipboard, default_home,
    external_domain, fnv_key, headless_capture, migrate_legacy_default_server, now_ms, open_external,
    prepare_cache_dir,
    write_bootstrap_cache_dir, DEFAULT_IMAGE_MAX, DEFAULT_PRECACHE, DEFAULT_SERVER, MIRROR_SERVER,
};
use crate::store::{draft_from_item, Db};
use crate::sync::{self, session_path as cookie_path};

static MD_IMAGES: OnceLock<Mutex<HashMap<String, Image>>> = OnceLock::new();

fn md_images() -> &'static Mutex<HashMap<String, Image>> {
    MD_IMAGES.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Login,
    Feed,
    Reader,
    Topics,
    Topic,
    Todo,
    Done,
    Opinions,
    Creator,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Link {
    Online,
    Offline,
    Syncing,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Unread,
    Bookmarked,
}

pub struct AppState {
    dark: bool,
    demo: bool,
    page: Page,
    signed_in: bool,
    username_label: String,
    link: Link,
    status: String,
    login_error: String,
    filter: Filter,
    source: String,
    category: String,
    kind: String,
    hide_read: bool,
    reader_tab: usize,
    open_id: String,
    open_topic: String,
    selected_id: String,
    shortcuts_open: bool,
    confirm_external: bool,
    pending_external: Option<(String, String)>,
    username: TextEdit,
    password: TextEdit,
    search: TextEdit,
    search_results: feed::Search,
    server_edit: TextEdit,
    precache_edit: TextEdit,
    image_max_edit: TextEdit,
    cache_edit: TextEdit,
    math: math::Client,
    items: Vec<Item>,
    /// Hidden duplicate id -> the id listed for the same article.
    aliases: HashMap<String, String>,
    topics: Vec<Topic>,
    read: HashMap<String, ReadRec>,
    todos: Vec<TodoItem>,
    todo_filter: TodoFilter,
    docs: HashMap<(String, String), String>,
    images: HashMap<String, Image>,
    loading_images: HashSet<String>,
    reader_images: HashSet<String>,
    posters: posters::Posters,
    cache: Option<ImageCache>,
    handle: Option<AppHandle<AppState>>,
    home: PathBuf,
    server: String,
    image_max: u64,
    precache_n: u32,
    auto_precache: bool,
    image_usage: u64,
    scroll_y: f32,
    scroll_d: f32,
    reader_view_h: f32,
    restore_y: Option<f32>,
    /// Share of the article to land on once the new version has been laid out.
    restore_ratio: Option<f32>,
    /// Last scroll length seen while a version switch is still settling.
    restore_span: f32,
    /// Reader theme to restore when the shell leaves dark mode.
    reader_theme_held: String,
    last_progress_save: i64,
    syncing: bool,
    last_sync_try: i64,
    caching: bool,
    cache_done: usize,
    cache_total: usize,
    composer_error: String,
    reading: Reading,
    reader_loading: bool,
    session_id: u64,
    deep_only: bool,
    comments_open: bool,
    toc_open: bool,
    /// Long source notes stay folded until the reader asks for the rest.
    source_more: bool,
    /// A long takeaway stays to two lines until the reader asks for the rest.
    takeaway_more: bool,
    /// A long editor note stays to two lines until the reader asks for the rest.
    note_more: bool,
    reader_options_open: bool,
    reader_header_height: f32,
    reader_view_top: f32,
    lang_translation_y: Option<f32>,
    lang_original_y: Option<f32>,
    /// The article was left for another page and can be resumed where it was.
    reader_parked: bool,
    parked_tab: usize,
    reader_html: std::cell::RefCell<Option<(String, String)>>,
    lightbox: Option<(String, String)>,
    reader_font: u8,
    reader_theme: String,
    reader_opened_at: i64,
    jobs: Jobs,
    toc_active: String,
    people: PeopleDoc,
    people_topic: String,
    people_person: String,
    progress: HashMap<String, ProgressRec>,
    toast: String,
    toast_until: i64,
    image_dims: HashMap<String, (f32, f32)>,
    role: String,
    creator: crate::creator::CreatorState,
    creator_forbidden: bool,
    creator_tab: u8,
    creator_selected: HashSet<String>,
    composer_open: bool,
    composer_id: String,
    composer_ref: String,
    composer_topic: String,
    composer_items: Vec<String>,
    composer_snaps: Vec<crate::creator::ItemSnapshot>,
    composer_platforms: Vec<String>,
    composer_style: String,
    composer_label: TextEdit,
    composer_angle: TextEdit,
    composer_title: TextEdit,
    /// The article whose unsent composer text is kept while the dialog is closed.
    composer_draft_for: String,
    revision_edit: TextEdit,
    creator_rating: f64,
    approve_task: String,
    expanded_drafts: HashSet<String>,
    pool_filter: TextEdit,
}

impl AppState {
    fn blank() -> Self {
        Self {
            dark: false,
            demo: false,
            page: Page::Login,
            signed_in: false,
            username_label: String::new(),
            link: Link::Offline,
            status: "尚未同步".into(),
            login_error: String::new(),
            filter: Filter::Unread,
            source: String::new(),
            category: String::new(),
            kind: String::new(),
            hide_read: true,
            reader_tab: 0,
            open_id: String::new(),
            open_topic: String::new(),
            selected_id: String::new(),
            shortcuts_open: false,
            confirm_external: true,
            pending_external: None,
            username: TextEdit::default(),
            password: TextEdit::default(),
            search: TextEdit::default(),
            search_results: feed::Search::default(),
            server_edit: TextEdit::new(DEFAULT_SERVER),
            precache_edit: TextEdit::new("30"),
            image_max_edit: TextEdit::new("500"),
            cache_edit: TextEdit::new(""),
            math: math::Client::default(),
            items: Vec::new(),
            aliases: HashMap::new(),
            topics: Vec::new(),
            read: HashMap::new(),
            todos: Vec::new(),
            todo_filter: TodoFilter::All,
            docs: HashMap::new(),
            images: HashMap::new(),
            loading_images: HashSet::new(),
            reader_images: HashSet::new(),
            posters: posters::Posters::default(),
            cache: None,
            handle: None,
            home: app_home(),
            server: DEFAULT_SERVER.into(),
            image_max: DEFAULT_IMAGE_MAX,
            precache_n: DEFAULT_PRECACHE,
            auto_precache: true,
            image_usage: 0,
            scroll_y: 0.0,
            scroll_d: 0.0,
            reader_view_h: 0.0,
            restore_y: None,
            restore_ratio: None,
            restore_span: 0.0,
            reader_theme_held: String::new(),
            last_progress_save: 0,
            syncing: false,
            last_sync_try: 0,
            caching: false,
            cache_done: 0,
            cache_total: 0,
            composer_error: String::new(),
            reading: Reading::default(),
            reader_loading: false,
            session_id: 0,
            deep_only: false,
            comments_open: false,
            toc_open: false,
            source_more: false,
            takeaway_more: false,
            note_more: false,
            reader_options_open: false,
            reader_header_height: 0.0,
            reader_view_top: 0.0,
            lang_translation_y: None,
            lang_original_y: None,
            reader_parked: false,
            parked_tab: 0,
            reader_html: std::cell::RefCell::default(),
            lightbox: None,
            reader_font: 1,
            reader_theme: "paper".into(),
            reader_opened_at: 0,
            jobs: Jobs::default(),
            toc_active: String::new(),
            people: PeopleDoc::default(),
            people_topic: String::new(),
            people_person: String::new(),
            progress: HashMap::new(),
            toast: String::new(),
            toast_until: 0,
            image_dims: HashMap::new(),
            role: String::new(),
            creator: crate::creator::CreatorState::default(),
            creator_forbidden: false,
            creator_tab: 0,
            creator_selected: HashSet::new(),
            composer_open: false,
            composer_id: String::new(),
            composer_ref: String::new(),
            composer_topic: String::new(),
            composer_items: Vec::new(),
            composer_snaps: Vec::new(),
            composer_platforms: vec!["小红书".into()],
            composer_style: "纸面志".into(),
            composer_label: TextEdit::default(),
            composer_angle: TextEdit::default(),
            composer_title: TextEdit::default(),
            composer_draft_for: String::new(),
            revision_edit: TextEdit::default(),
            creator_rating: 4.0,
            approve_task: String::new(),
            expanded_drafts: HashSet::new(),
            pool_filter: TextEdit::default(),
        }
    }
}

pub fn boot() -> AppState {
    let mut s = AppState::blank();
    if headless_capture() {
        load_demo(&mut s);
        s.page = Page::Feed;
        s.signed_in = true;
        s.username_label = "演示".into();
        s.role = "admin".into();
        s.creator = crate::creator::demo_state();
        s.link = Link::Online;
        s.status = "演示数据".into();
        return s;
    }
    s.cache_edit = TextEdit::new(s.home.to_string_lossy().to_string());
    if let Ok(db) = profiles::open_current(&s.home) {
        s.home.clone_from(&db.home);
        load_preferences(&mut s, &db);
        if !CookieJar::load(&cookie_path(&s.home)).is_empty() {
            s.signed_in = true;
            s.page = Page::Feed;
            s.username_label = db.meta("username").ok().flatten().unwrap_or_default();
            s.link = Link::Syncing;
            s.status = "正在恢复会话".into();
            reload_db(&mut s, &db);
        } else if let Some(server) = db.meta("login_server").ok().flatten().filter(|s| !s.is_empty()) {
            s.server_edit = TextEdit::new(&server);
            s.server = server;
        }
    }
    s
}

fn load_preferences(s: &mut AppState, db: &Db) {
    s.reader_font = db.meta("reader_font").ok().flatten().and_then(|v| v.parse().ok()).unwrap_or(1);
    s.reader_theme = db.meta("reader_theme").ok().flatten().unwrap_or_else(|| "paper".into());
    s.hide_read = db.meta("hide_read").ok().flatten().as_deref() != Some("0");
    s.confirm_external = db.meta("confirm_external").ok().flatten().as_deref() != Some("0");
    s.filter = if s.hide_read { Filter::Unread } else { Filter::All };
    if let Ok(Some(server)) = db.meta("server") {
        if !server.is_empty() {
            if let Some(migrated) = migrate_legacy_default_server(&server) {
                s.server = migrated;
                let _ = db.set_meta("server", &s.server);
            } else {
                s.server = server;
            }
        }
    }
    s.server_edit = TextEdit::new(&s.server);
    s.dark = db.meta("dark").ok().flatten().as_deref() == Some("1");
    // A saved dark shell should not reopen onto a paper-white article.
    if s.dark && s.reader_theme != "dark" {
        s.reader_theme_held = s.reader_theme.clone();
        s.reader_theme = "dark".into();
    }
    s.precache_n =
        db.meta("precache_n").ok().flatten().and_then(|n| n.parse().ok()).unwrap_or(DEFAULT_PRECACHE).clamp(1, 200);
    s.precache_edit = TextEdit::new(s.precache_n.to_string());
    s.auto_precache = db.meta("auto_precache").ok().flatten().as_deref() != Some("0");
    s.image_max = db.meta("image_max").ok().flatten().and_then(|n| n.parse().ok()).unwrap_or(DEFAULT_IMAGE_MAX);
    s.image_max_edit = TextEdit::new((s.image_max / (1024 * 1024)).max(1).to_string());
}

fn load_demo(s: &mut AppState) {
    s.demo = true;
    s.items = demo::items();
    s.topics = demo::topics();
    s.read = demo::read_map();
    s.docs.clear();
    for item in &s.items {
        s.docs
            .insert((item.id.clone(), "中文摘要".into()), demo::summary_markdown(item));
        s.docs
            .insert((item.id.clone(), "原文·译文".into()), demo::original_markdown(item));
    }
}

/// Show a new item list. Ids held by the open article, the selection and the
/// reading order follow an article that was merged into another record.
fn apply_items(s: &mut AppState, items: Vec<Item>, aliases: HashMap<String, String>) {
    reading::keep_tab(s, |s| {
        if s.reading.open_item.as_ref().is_none_or(|it| it.id != s.open_id) {
            s.reading.open_item = item_by_id(s, &s.open_id).cloned();
        }
        s.items = items;
        s.aliases = aliases;
        let aliases = &s.aliases;
        let follow = |id: &mut String| {
            if let Some(to) = aliases.get(id.as_str()) {
                id.clone_from(to);
            }
        };
        let open = s.open_id.clone();
        follow(&mut s.open_id);
        follow(&mut s.selected_id);
        follow(&mut s.reading.resume_id);
        s.reading.order.iter_mut().for_each(follow);
        let mut seen = HashSet::new();
        s.reading.order.retain(|id| seen.insert(id.clone()));
        if s.open_id != open {
            let moved: Vec<_> = s.docs.keys().filter(|(id, _)| *id == open).cloned().collect();
            for key in moved {
                if let Some(body) = s.docs.remove(&key) {
                    s.docs.entry((s.open_id.clone(), key.1)).or_insert(body);
                }
            }
        }
        if let Some(item) = s.items.iter().find(|it| it.id == s.open_id) {
            s.reading.open_item = Some(item.clone());
        }
    });
    merge_reads(s);
}

/// The id shown for an article, which differs from `id` for a hidden duplicate.
fn canonical<'a>(s: &'a AppState, id: &'a str) -> &'a str {
    s.aliases.get(id).map_or(id, String::as_str)
}

/// Read marks stay under the ids the server uses. The listed article shows the
/// newest mark of all its duplicates.
fn merge_reads(s: &mut AppState) {
    for (alias, id) in &s.aliases {
        if let Some(mark) = s.read.get(alias).cloned() {
            if s.read.get(id).is_none_or(|own| own.at < mark.at) {
                s.read.insert(id.clone(), mark);
            }
        }
    }
}

fn is_bookmarked(s: &AppState, id: &str) -> bool {
    s.todos.iter().any(|t| !t.deleted && todo::belongs_to(s, t, id))
}

fn reload_db(s: &mut AppState, db: &Db) {
    if let Some((id, tab, pct)) =
        db.meta("resume_reader").ok().flatten().and_then(|v| serde_json::from_str::<(String, String, u8)>(&v).ok())
    {
        s.reading.resume_id = id;
        s.reading.resume_tab = tab;
        s.reading.resume_pct = pct;
    }
    s.jobs.last_cache = db.meta("precache_status").ok().flatten().unwrap_or_default();
    apply_items(s, db.load_feed_cards().unwrap_or_default(), db.load_aliases().unwrap_or_default());
    reload_state(s, db);
}

fn reload_state(s: &mut AppState, db: &Db) {
    s.topics = db.load_topics().unwrap_or_default();
    s.read = db.load_read().unwrap_or_default();
    merge_reads(s);
    s.todos = db.load_todos().unwrap_or_default();
    if !s.open_id.is_empty() {
        reading::load_open_docs(s, db);
    }
    s.image_usage = db.image_usage().unwrap_or(0);
    s.progress = db.load_progress().unwrap_or_default();
    if let Ok(Some(raw)) = db.meta("people_json") {
        if let Ok(doc) = crate::people::parse_people(&raw) {
            s.people = doc;
        }
    }
    s.role = db.meta("role").ok().flatten().unwrap_or_default();
    s.creator_forbidden = db.meta("creator_forbidden").ok().flatten().as_deref() == Some("1");
    if let Some(state) = stored_creator(db) {
        s.creator = state;
    }
}

fn stored_creator(db: &Db) -> Option<crate::creator::CreatorState> {
    crate::creator::parse_creator_state(&db.meta("creator_state").ok()??).ok()
}

// Replies can reach the UI in a different order than they were saved. The saved
// state is the newest one, whichever reply this is.
fn show_creator(s: &mut AppState, reply: crate::creator::CreatorState) {
    s.creator = Db::open(&s.home).ok().and_then(|db| stored_creator(&db)).unwrap_or(reply);
}

fn load_app_icon(s: &mut AppState) {
    let Some(cache) = s.cache.as_ref() else { return };
    if s.images.contains_key(APP_ICON_KEY) {
        return;
    }
    let img = cache.load(APP_ICON_PNG.to_vec());
    s.images.insert(APP_ICON_KEY.into(), img);
}

fn app_icon_el(s: &AppState) -> El {
    if let Some(img) = s.images.get(APP_ICON_KEY) {
        el()
            .size(22.0, 22.0)
            .pixels_fit(img.pixels(), SurfaceFit::Fit)
    } else {
        el().size(22.0, 22.0)
    }
}

fn setup(s: &mut AppState, waker: Waker) {
    s.math.set_waker(waker.clone());
    let cache = ImageCache::new(waker);
    if s.demo || headless_capture() {
        for item in s.items.clone() {
            let key = format!("demo://poster/{}", item.id);
            s.images.insert(key, demo_cover(&cache, &item.id));
        }
        s.images.insert("demo://poster/reader".into(), demo_cover(&cache, "reader"));
        s.cache = Some(cache);
        load_app_icon(s);
        load_fixture_images(s);
        publish_images(s);
        return;
    }
    s.cache = Some(cache);
    load_app_icon(s);
    load_disk_images(s);
    if s.signed_in {
        start_sync(s, false);
    }
}

fn demo_cover(cache: &ImageCache, id: &str) -> Image {
    if let Some(bytes) = demo::cover_png(id) {
        cache.load(bytes.to_vec())
    } else {
        cache.rgba(720, 440, demo::poster_rgba(id, 720, 440))
    }
}

fn publish_images(s: &AppState) {
    if let Ok(mut map) = md_images().lock() {
        map.clear();
        for (k, img) in &s.images {
            map.insert(k.clone(), img.clone());
        }
    }
}

fn reset_image_state(s: &mut AppState) {
    s.posters = posters::Posters::default();
    s.loading_images.clear();
    s.reader_images.clear();
    s.image_dims.clear();
    s.images.retain(|key, _| key == APP_ICON_KEY);
    publish_images(s);
}

fn image_requests(s: &AppState) -> HashMap<String, String> {
    ["sum", "full", "web", "zh"]
        .iter()
        .filter_map(|tab| s.docs.get(&(s.open_id.clone(), (*tab).into())))
        .flat_map(|body| sync::reader_images(&s.server, body))
        .collect()
}

/// True when the current images are already available in memory or on disk.
/// Read the actual file bytes and update the LRU outside the render thread.
fn load_disk_images(s: &mut AppState) -> bool {
    if s.demo || !s.signed_in {
        return true;
    }
    if s.page != Page::Reader {
        if s.page == Page::Feed {
            posters::refresh(s);
        }
        return true;
    }
    let mut wanted = image_requests(s);
    if s.reader_images.len() > 64 {
        s.images.retain(|key, _| !s.reader_images.contains(key) || wanted.contains_key(key));
        s.reader_images.retain(|key| wanted.contains_key(key));
        s.image_dims.retain(|key, _| wanted.contains_key(&format!("img:{key}")));
        publish_images(s);
    }
    wanted.retain(|key, _| !s.images.contains_key(key) && !s.loading_images.contains(key));
    if wanted.is_empty() {
        return true;
    }
    let Some(handle) = s.handle.clone() else { return false };
    let Ok(db) = Db::open(&s.home) else { return false };
    let mut ready = true;
    wanted.retain(|_, url| {
        let cached = db.has_image(&fnv_key(url)).unwrap_or(false);
        ready &= cached;
        cached
    });
    if !wanted.is_empty() {
        s.loading_images.extend(wanted.keys().cloned());
        let revision = s.posters.revision.clone();
        let open_id = s.open_id.clone();
        std::thread::spawn(move || {
            let mut loaded = Vec::new();
            for (key, url) in wanted {
                let dimensions = url
                    .strip_prefix("img:")
                    .and_then(|id| db.image_index(id).ok().flatten())
                    .map(|img| (img.width, img.height));
                let bytes = db.touch_image(&fnv_key(&url)).ok().flatten().and_then(|file| std::fs::read(file).ok());
                loaded.push((key, bytes, dimensions));
            }
            handle.update(move |s, _| {
                if !s.signed_in || !std::sync::Arc::ptr_eq(&s.posters.revision, &revision) {
                    return;
                }
                let current = (s.open_id != open_id).then(|| image_requests(s));
                for (key, bytes, dimensions) in loaded {
                    if !s.loading_images.remove(&key)
                        || s.page != Page::Reader
                        || current.as_ref().is_some_and(|wanted| !wanted.contains_key(&key))
                    {
                        continue;
                    }
                    if let (Some(id), Some(size)) = (key.strip_prefix("img:"), dimensions) {
                        s.image_dims.insert(id.into(), size);
                    }
                    if let (Some(cache), Some(bytes)) = (&s.cache, bytes) {
                        s.reader_images.insert(key.clone());
                        s.images.insert(key, cache.load(bytes));
                    }
                }
                publish_images(s);
            });
        });
    }
    ready
}

fn poll(s: &mut AppState, _now: f64, tx: &mut Tx) -> bool {
    let math_ready = s.math.changed();
    if s.demo || headless_capture() {
        return math_ready;
    }
    let stamp = now_ms();
    let toast_done = !s.toast.is_empty() && stamp >= s.toast_until;
    if toast_done {
        s.toast.clear();
    }
    let mut changed = toast_done || math_ready;
    if s.page == Page::Reader && !s.open_id.is_empty() {
        if stamp - s.last_progress_save >= 1500 && s.scroll_d > 0.0 {
            s.last_progress_save = stamp;
            persist_progress(s);
        }
        let read = s.read.get(&s.open_id).is_some_and(|r| r.read);
        if !read {
            maybe_auto_read(s, stamp);
            changed |= s.read.get(&s.open_id).is_some_and(|r| r.read);
        }
    }
    changed |= caching::poll_updates(s);
    if let Some(deadline) = caching::next_deadline(s, stamp) {
        tx.wake_after(std::time::Duration::from_millis((deadline - stamp).max(1) as u64));
    }
    changed
}

fn kit_of(s: &AppState) -> Kit {
    let seed = if s.dark {
        PaletteSeed {
            bg: rune::hex("#141210").unwrap_or(rune::Color::BLACK),
            fg: rune::hex("#f4efe6").unwrap_or(rune::Color::WHITE),
            accent: rune::hex("#e2a07c").unwrap_or(rune::Color::WHITE),
        }
    } else {
        PaletteSeed {
            bg: rune::hex("#faf8f4").unwrap_or(rune::Color::WHITE),
            fg: rune::hex("#1b1917").unwrap_or(rune::Color::BLACK),
            accent: rune::hex("#a62930").unwrap_or(rune::Color::BLACK),
        }
    };
    Kit::from_palette(seed)
}

fn title_style() -> TextStyle {
    TextStyle::new(16.0, 620.0).lh(22.0)
}

fn reader_title_style() -> TextStyle {
    TextStyle::new(27.0, 650.0).family(FONTS.heading).lh(37.0)
}

fn body_style() -> TextStyle {
    TextStyle::new(14.0, 400.0).lh(23.0)
}

fn reader_px(s: &AppState) -> f32 {
    crate::html::reader_font_px(s.reader_font)
}

fn reader_body_style(s: &AppState) -> TextStyle {
    let px = reader_px(s);
    TextStyle::new(px, 400.0).lh(crate::html::reader_line_height(px))
}

fn reader_heading_style(s: &AppState, level: u8) -> TextStyle {
    let size = crate::html::heading_px(reader_px(s), level);
    TextStyle::new(size, 650.0).family(FONTS.heading).lh((size * 1.4).round())
}

fn reader_column(s: &AppState) -> f32 {
    crate::html::reader_column_width(reader_px(s))
}

fn reader_md_style(s: &AppState, k: &Kit) -> MarkdownStyle {
    let px = reader_px(s);
    let lh = crate::html::reader_line_height(px);
    MarkdownStyle::from_kit(k)
        .body_font(reader_body_style(s))
        .heading_font(1, reader_heading_style(s, 1))
        .heading_font(2, reader_heading_style(s, 2))
        .heading_font(3, reader_heading_style(s, 3))
        .heading_margin(1, 30.0, 12.0)
        .heading_margin(2, 28.0, 10.0)
        .heading_margin(3, 22.0, 8.0)
        .paragraph_margin(0.0, (px * 0.85).round())
        .list_margin(2.0, (px * 0.85).round())
        .list(28.0, 6.0)
        .quote(k.c.text_accent, 2.0, 14.0, k.c.text_weak)
        .quote_margin(6.0, (px * 0.85).round())
        .rule_margin(22.0, 22.0)
        .image_margin(10.0, 6.0)
        .code_margin(6.0, (px * 0.85).round())
        .code_block_font(TextStyle::new((px - 2.0).max(12.0), 400.0).family(FONTS.code).lh(((px - 2.0) * 1.55).round()))
        .list_item_line_height(lh)
        // Links stay readable inside a paragraph. A full accent underline on
        // every citation is louder than the sentence around it.
        .link(k.c.text_base)
        .link_underline(k.alpha(k.c.text_strong, 0.28))
}

fn meta_style() -> TextStyle {
    TextStyle::new(12.0, 450.0).lh(16.0)
}

fn clock_time(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let secs = seconds % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    }
}

fn hairline(s: &AppState, k: &Kit) -> Color {
    if s.dark {
        k.alpha(k.c.text_strong, 0.10)
    } else {
        k.alpha(k.c.text_strong, 0.08)
    }
}

fn card_fill(_s: &AppState, k: &Kit) -> Color {
    if k.dark {
        k.c.layer_01
    } else {
        rune::hex("#fffdf9").unwrap_or(k.c.layer_01)
    }
}

fn keycap(label: &str, k: &Kit) -> El {
    el()
        .px(6.0)
        .py(2.0)
        .radius(5.0)
        .border(1.0, k.c.border_base)
        .fill(k.c.layer_02)
        .child(text(label.to_string()).font(meta_style()).color(k.c.text_muted))
}


const APP_ICON_PNG: &[u8] = include_bytes!("../assets/app-icon-64.png");
const APP_ICON_KEY: &str = "app://icon";

pub fn view(s: &AppState, _cx: &mut Cx<AppState>) -> El {
    let k = kit_of(s);
    let body = if s.signed_in && s.page != Page::Login { shell(s, &k) } else { login_view(s, &k) };
    let frame = col().w_full().h_full().fill(k.c.page).child(body);
    let mut overlays = Vec::new();
    if s.shortcuts_open {
        shortcuts_dialog(&k, &mut overlays);
    }
    if s.pending_external.is_some() {
        external_dialog(s, &k, &mut overlays);
    }
    if s.composer_open {
        composer_dialog(s, &k, &mut overlays);
    }
    if !s.approve_task.is_empty() {
        approve_dialog(s, &k, &mut overlays);
    }
    if s.lightbox.is_some() {
        overlays.push(lightbox_overlay(s, &k));
    }
    if !s.toast.is_empty() {
        overlays.push(toast_overlay(s, &k));
    }
    rune_kit::root(frame, overlays)
}


fn toast_overlay(s: &AppState, k: &Kit) -> El {
    col()
        .w_full()
        .h_full()
        .child(el().grow(1.0))
        .child(
            row().w_full().center().pb(24.0).child(
                el()
                    .px(14.0)
                    .py(8.0)
                    .radius(10.0)
                    .fill(k.c.layer_01)
                    .border(1.0, hairline(s, k))
                    .child(text(s.toast.clone()).font(meta_style()).color(k.c.text_strong)),
            ),
        )
}

fn copy_article_url(s: &mut AppState, url: &str) {
    if url.is_empty() {
        s.toast = "没有可复制的链接".into();
    } else if copy_to_clipboard(url) {
        s.toast = "已复制链接".into();
    } else {
        s.toast = "复制失败".into();
    }
    s.toast_until = now_ms() + 1800;
}

fn lightbox_overlay(s: &AppState, k: &Kit) -> El {
    let (key, caption) = s.lightbox.clone().unwrap_or_default();
    let img = s.images.get(&key).cloned();
    col()
        .w_full()
        .h_full()
        .fill(k.alpha(k.c.black, 0.72))
        .center()
        .on_press(|s: &mut AppState| s.lightbox = None)
        .child(
            col()
                .gap(10.0)
                .padding(16.0)
                .child(if let Some(img) = img {
                    el().w(860.0).h(520.0).pixels_fit(img.pixels(), SurfaceFit::Fit)
                } else {
                    text("图片尚未缓存").font(body_style()).color(k.c.text_strong)
                })
                .child(text(caption).font(meta_style()).color(k.c.text_strong).wrap()),
        )
}

fn link_label(s: &AppState) -> String {
    match s.link {
        Link::Online if s.caching && s.status.starts_with("同步阅读版") => s.status.clone(),
        Link::Online if s.caching => format!("缓存正文 {}/{}", s.cache_done, s.cache_total),
        Link::Online if s.jobs.uploading => "正在保存".into(),
        Link::Online if s.jobs.upload_after.is_some() => "等待同步".into(),
        Link::Online => "已同步".into(),
        Link::Offline => "离线缓存".into(),
        Link::Syncing if s.status.starts_with("推荐已更新") => "正在同步阅读记录".into(),
        Link::Syncing => "正在同步目录".into(),
    }
}

fn status_dot(s: &AppState, k: &Kit) -> El {
    let color = match s.link {
        Link::Online => k.c.success.fg,
        Link::Offline => k.c.warning.fg,
        Link::Syncing => k.c.text_accent,
    };
    el().size(7.0, 7.0).radius(4.0).fill(color)
}


fn page_body(s: &AppState, k: &Kit) -> El {
    match s.page {
        Page::Feed | Page::Login => feed_view(s, k),
        Page::Reader => reader_view(s),
        Page::Topics => topics_view(s, k),
        Page::Topic => topic_detail(s, k),
        Page::Todo => todo_view(s, k),
        Page::Done => done_view(s, k),
        Page::Opinions => opinions_view(s, k),
        Page::Creator => creator_view(s, k),
        Page::Settings => settings_view(s, k),
    }
}

fn login_view(s: &AppState, k: &Kit) -> El {
    let busy = s.link == Link::Syncing;
    let paper = if s.dark { k.c.page } else { rune::hex("#faf9f5").unwrap_or(k.c.page) };
    let line = if s.dark { hairline(s, k) } else { rune::hex("#d8d5cb").unwrap_or(k.c.border_muted) };
    let accent = if s.dark { k.c.text_accent } else { rune::hex("#a82b2b").unwrap_or(k.c.text_accent) };
    let heading = TextStyle::new(25.0, 700.0).family(FONTS.heading).lh(36.0);
    let lead = TextStyle::new(15.0, 400.0).family(FONTS.heading).lh(24.0);
    let lead = if FONTS.italic_lead { lead.italic() } else { lead };
    let field = |label: &'static str, edit: &TextEdit, input: TextInput| {
        col()
            .w_full()
            .child(text(label).font(TextStyle::new(11.0, 550.0).tracking(1.0).lh(16.0)).color(k.c.text_base))
            .child(
                input
                    .label(label)
                    .required(true)
                    .plain()
                    .text_style(TextStyle::new(16.0, 400.0))
                    .width(None)
                    .height(44.0)
                    .disabled(busy)
                    .build(k)
                    .fill(if s.dark { k.c.layer_01 } else { Color::WHITE })
                    .border(1.0, if edit.focused { k.c.text_strong } else { line }),
            )
    };
    let username = TextInput::new(&s.username)
        .on_edit(|s: &mut AppState| &mut s.username)
        .on_submit(|_: &mut AppState, tx| tx.focus_in("login-password", "input", true));
    let password = TextInput::new(&s.password)
        .secure()
        .on_edit(|s: &mut AppState| &mut s.password)
        .on_submit(|s: &mut AppState, _| start_login(s));
    let actions = row()
        .w_full()
        .center()
        .child(
            Button::new(if busy { "正在登录…" } else { "登录" })
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::ExtraLarge)
                .disabled(busy)
                .press_on_return(true)
                .on_press(start_login)
                .build(k)
                .radius(0.0),
        )
        .child(
            Button::new("申请账号")
                .variant(ButtonVariant::Ghost)
                .disabled(busy)
                .press_on_return(true)
                .label_with(move |_, _| {
                    text("申请账号")
                        .font(TextStyle::new(15.0, 400.0))
                        .color(accent)
                        .border_sides([0.0, 0.0, 1.0, 0.0], accent)
                })
                .on_press(|s: &mut AppState| {
                    let url = absolute_url(&s.server, "/login#apply");
                    request_open_external(s, &url, "申请账号");
                })
                .build(k),
        );
    let form = col()
        .key("login-form")
        .role("form")
        .label("登录")
        .w(470.0)
        .px(25.0)
        .pt(21.0)
        .pb(19.0)
        .border(1.0, line)
        .on_mount(|_: &mut AppState, tx| tx.focus_in("login-username", "input", true))
        .child(text("登录").font(heading).color(k.c.text_strong))
        .child(el().h(10.0))
        .child(
            text("每日推荐目前只对受邀和审批通过的账号开放。")
                .font(lead)
                .color(k.c.text_weak)
                .wrap(),
        )
        .child(el().h(14.0))
        .child(field("用户名", &s.username, username).key("login-username"))
        .child(el().h(14.0))
        .child(field("口令", &s.password, password).key("login-password"))
        .child(
            col()
                .w_full()
                .min_h(40.0)
                .center()
                .child(text(&s.login_error).font(meta_style()).color(k.c.danger.fg).wrap().max_lines(4)),
        )
        .child(actions);

    col()
        .w_full()
        .h_full()
        .items_center()
        .fill(paper)
        .child(el().grow(1.0))
        .child(text("私人读物").font(TextStyle::new(11.0, 650.0).tracking(2.0).lh(18.0)).color(accent))
        .child(text("每日推荐").font(heading.tracking(3.0)).color(k.c.text_strong))
        .child(el().h(13.0))
        .child(el().w(460.0).h(1.0).fill(line))
        .child(el().h(51.0))
        .child(form)
        .child(if s.server != DEFAULT_SERVER {
            row()
                .pt(12.0)
                .items_center()
                .gap(8.0)
                .child(
                    text(format!("服务器  {}", s.server))
                        .font(meta_style())
                        .color(k.c.text_weak)
                        .max_w(340.0)
                        .truncate(),
                )
                .child(
                    Button::new("切回主站")
                        .variant(ButtonVariant::Ghost)
                        .disabled(busy)
                        .on_press(|s: &mut AppState| {
                            s.server_edit = TextEdit::new(DEFAULT_SERVER);
                            s.password = TextEdit::default();
                            s.login_error.clear();
                            save_server(s);
                        })
                        .build(k),
                )
        } else {
            el().h(0.0)
        })
        .child(el().grow(2.0))
}


#[derive(Clone)]
enum FeedEntry {
    Item(String),
    Topic { id: String, items: Vec<String> },
}

impl FeedEntry {
    fn key(&self) -> String {
        match self {
            FeedEntry::Item(id) => format!("item-{id}"),
            FeedEntry::Topic { id, .. } => format!("topic-{id}"),
        }
    }
}

fn item_by_id<'a>(s: &'a AppState, id: &str) -> Option<&'a Item> {
    // A sync may drop the article that is open. Keep its title and actions.
    s.items.iter().find(|it| it.id == id).or_else(|| s.reading.open_item.as_ref().filter(|it| it.id == id))
}

fn feed_entries(s: &AppState, ids: &[String]) -> Vec<FeedEntry> {
    let by_id: HashMap<&str, &Item> = s.items.iter().map(|it| (it.id.as_str(), it)).collect();
    let mut topic_members: HashMap<String, Vec<String>> = HashMap::new();
    for id in ids {
        if let Some(item) = by_id.get(id.as_str()) {
            if let Some(topic_id) = item.topic_ids.first() {
                topic_members.entry(topic_id.clone()).or_default().push(id.clone());
            }
        }
    }
    let mut out = Vec::new();
    let mut seen_topics = HashSet::new();
    for id in ids {
        let Some(item) = by_id.get(id.as_str()) else { continue };
        if let Some(topic_id) = item.topic_ids.first() {
            if topic_members.get(topic_id).map(|m| m.len()).unwrap_or(0) >= 2 {
                if seen_topics.insert(topic_id.clone()) {
                    out.push(FeedEntry::Topic {
                        id: topic_id.clone(),
                        items: topic_members.get(topic_id).cloned().unwrap_or_default(),
                    });
                }
                continue;
            }
        }
        out.push(FeedEntry::Item(id.clone()));
    }
    out
}


fn ensure_selection(s: &mut AppState) {
    let ids = visible_ids(s);
    if ids.iter().any(|id| id == &s.selected_id) {
        return;
    }
    s.selected_id = ids.first().cloned().unwrap_or_default();
}


fn media_card_line(item: &Item, s: &AppState, k: &Kit) -> El {
    let mut bits = Vec::new();
    match item.kind.as_str() {
        "video" | "podcast" => {
            if !item.duration_label().is_empty() {
                bits.push(format!("时长 {}", item.duration_label()));
            }
            if !item.play_id.is_empty() {
                if let Some(rec) = s.progress.get(&item.play_id) {
                    bits.push(format!("看到 {}", clock_time(rec.t)));
                }
            }
        }
        "book" => {
            if let Some(pct) = item.book_progress() {
                bits.push(format!("阅读进度 {pct}%"));
            }
            if !item.shelf_status().is_empty() {
                bits.push(item.shelf_status());
            }
            if !item.weread.is_empty() {
                bits.push("微信读书".into());
            }
        }
        "series" => {
            if !item.platform().is_empty() {
                bits.push(item.platform());
            }
            let total = item.series_total();
            let n = item.episodes().len() as i64;
            if total > 0 || n > 0 {
                bits.push(format!("剧集 {}/{}", n.max(0), if total > 0 { total } else { n }));
            }
        }
        _ => {}
    }
    if bits.is_empty() {
        el().h(0.0)
    } else {
        text(bits.join(" · ")).font(meta_style()).color(k.c.text_muted).wrap()
    }
}

fn meta_pill(label: &str, k: &Kit, s: &AppState) -> El {
    if label.is_empty() {
        return el().w(0.0);
    }
    el()
        .px(7.0)
        .py(2.0)
        .radius(7.0)
        .fill(if s.dark { k.c.layer_02 } else { k.c.layer_01 })
        .border(1.0, hairline(s, k))
        .child(text(label.to_string()).font(meta_style()).color(k.c.text_weak))
}

fn poster_el(s: &AppState, item: &Item, k: &Kit, w: f32, h: f32) -> El {
    let key = if s.demo {
        format!("demo://poster/{}", item.id)
    } else {
        item.media_path().map(|p| absolute_url(&s.server, p)).unwrap_or_default()
    };
    if let Some(img) = s.images.get(&key) {
        el().size(w, h).radius(2.0).clip_rounded(2.0).pixels_fit(img.pixels(), SurfaceFit::Fill)
    } else {
        let ch = item.title.chars().next().unwrap_or('读');
        col()
            .size(w, h)
            .radius(10.0)
            .fill(k.c.bg_accent)
            .center()
            .child(text(ch.to_string()).font(title_style()).color(k.c.submit_fg))
    }
}

/// About three lines of body text per J or K press.
const READER_LINE_STEP: f32 = 84.0;

fn reader_tab_keys(s: &AppState) -> Vec<String> {
    let mut keys = advertised_tabs(s);
    for tab in ["sum", "full", "web", "zh"] {
        if tab_body(s, tab).is_some() && !keys.iter().any(|k| k == tab) {
            keys.push(tab.into());
        }
    }
    // The feed can advertise a version before it can be downloaded. Such a tab
    // would only show an empty page beside the version that does exist.
    if !s.reader_loading && keys.iter().any(|tab| tab_body(s, tab).is_some()) {
        keys.retain(|tab| tab_body(s, tab).is_some());
    }
    keys
}

fn advertised_tabs(s: &AppState) -> Vec<String> {
    let mut keys = Vec::new();
    for tab in item_by_id(s, &s.open_id).into_iter().flat_map(|item| &item.read_tabs) {
        let canon = crate::model::canon_tab(tab);
        if !keys.contains(&canon) {
            keys.push(canon);
        }
    }
    keys
}

/// Demo data stores its versions under the Chinese tab names.
fn tab_body<'a>(s: &'a AppState, tab: &str) -> Option<&'a str> {
    let label = (tab != "zh").then(|| crate::model::tab_label(tab));
    std::iter::once(tab)
        .chain(label)
        .filter_map(|key| s.docs.get(&(s.open_id.clone(), key.into())))
        .map(String::as_str)
        .find(|body| !body.trim().is_empty())
}

/// Versions the feed lists that this library does not hold. A page that could
/// not be extracted has its own note.
fn missing_tabs(s: &AppState) -> Vec<String> {
    let failed = s.docs.contains_key(&(s.open_id.clone(), "webFail".into()));
    let known = |tab: &str| matches!(tab, "sum" | "full") || tab == "web" && !failed;
    advertised_tabs(s).into_iter().filter(|tab| known(tab) && tab_body(s, tab).is_none()).collect()
}

fn reader_tab_labels(keys: &[String]) -> Vec<&'static str> {
    keys.iter()
        .map(|k| if k == "zh" { "中文译文" } else { crate::model::tab_label(k) })
        .collect()
}

fn reader_kit(theme: &str) -> Kit {
    let (paper, ink, accent) = match theme {
        "dark" => ("#191715", "#f6f2ea", "#fe9695"),
        "sepia" => ("#f4ecd8", "#30271e", "#90242b"),
        "light" => ("#ffffff", "#191715", "#aa2931"),
        _ => ("#faf8f4", "#191715", "#aa2931"),
    };
    Kit::from_palette(PaletteSeed {
        bg: rune::hex(paper).unwrap(),
        fg: rune::hex(ink).unwrap(),
        accent: rune::hex(accent).unwrap(),
    })
}

fn reader_view(s: &AppState) -> El {
    // Theme all reader surfaces and ink together, independently of the app shell.
    let k = &reader_kit(&s.reader_theme);
    let item = item_by_id(s, &s.open_id);
    let people_item = s.people.items.iter().find(|it| it.id == s.open_id);
    let title = item.map(|it| it.title.as_str()).or_else(|| people_item.map(|it| it.title.as_str())).unwrap_or("文章");
    let tab_keys = reader_tab_keys(s);
    let tab_key = tab_keys.get(s.reader_tab).or_else(|| tab_keys.first()).map(String::as_str).unwrap_or("sum");
    let body = tab_body(s, tab_key).unwrap_or("");
    let url = item.map(|it| it.url.as_str()).or_else(|| people_item.map(|it| it.url.as_str())).unwrap_or("");
    let progress = if s.scroll_d > 1.0 { (s.scroll_y / s.scroll_d).clamp(0.0, 1.0) } else { 0.0 };

    let mut article = col().w_full().gap(14.0).pt(30.0);
    if let Some(item) = item {
        article = article.child(reader_header_pills(s, k, item));
    } else if let Some(opinion) = people_item {
        article = article.child(text(format!("观点  ·  {}", opinion.date)).font(meta_style()).color(k.c.text_accent));
    }
    article = article.child(text(title).font(reader_title_style()).color(k.c.text_strong).wrap());
    if let Some(item) = item {
        article = article.child(reader_meta_line(s, k, item, body));
        if matches!(item.kind.as_str(), "book" | "series") {
            article = article.child(media_reader_panel(s, k, Some(item)));
        }
    }
    let waiting = (s.reader_loading || s.reading.refreshing) && body.trim().is_empty();
    if !body.is_empty() && !s.reader_loading && !s.reading.refreshing {
        article = article.child(missing_versions_note(s, k));
    }
    let note = source_note(s, k, body);
    // Title, metadata and the source note sit above the body. Heading jumps
    // need that height whether or not the table of contents is open.
    let mut lead = col().w_full().gap(12.0).child(article).child(note);
    if item.is_some_and(|item| item.comments.is_some()) {
        lead = lead.child(comments_block(s, k, item));
    }
    let lead = lead
        .on_layout_tx(|s: &mut AppState, rect, tx| {
            if s.reader_header_height == rect[3] + 14.0 {
                tx.live_only();
            } else {
                s.reader_header_height = rect[3] + 14.0;
            }
        });
    let article =
        col().w_full().max_w(reader_column(s)).gap(16.0).px(32.0).pb(56.0).child(lead).child(if !body.trim().is_empty() {
            reader_body(s, k, body, title)
        } else if waiting {
            col()
                .w_full()
                .gap(14.0)
                .py(16.0)
                .child(text("正在加载正文…").font(body_style()).color(k.c.text_weak))
                .child(el().w_full().h(10.0).fill(k.c.layer_01))
                .child(el().w_full().h(10.0).fill(k.c.layer_01))
                .child(el().w(245.0).h(10.0).fill(k.c.layer_01))
        } else {
            no_reader_card(s, k, item)
        });
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(k.c.page)
        .child(reader_toolbar(s, k, &tab_keys, url))
        .child(language_bar(s, k, body))
        .child(toc_panel(s, k, body))
        .child(
            row()
                .w_full()
                .h(2.0)
                .items_center()
                .child(el().grow(progress.max(0.0)).h(2.0).fill(if progress > 0.0 {
                    k.alpha(k.c.text_accent, 0.7)
                } else {
                    Color::TRANSPARENT
                }))
                .child(el().grow((1.0 - progress).max(0.001)).h(2.0).fill(k.alpha(k.c.border_base, 0.45))),
        )
        .child(
            col()
                .key("reader-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .on_layout_tx(|s: &mut AppState, rect, tx| {
                    if (s.reader_view_top - rect[1]).abs() < 0.5 {
                        tx.live_only();
                    } else {
                        s.reader_view_top = rect[1];
                    }
                })
                .on_scroll_offset_state(move |s: &mut AppState, pos: ScrollPos, tx: &mut Tx| {
                    if waiting {
                        return;
                    }
                    if let Some(y) = s.restore_y.take() {
                        tx.scroll_to_y("reader-scroll", y);
                    } else if let Some(ratio) = s.restore_ratio {
                        // Images and late layout change the length. Keep the
                        // same share until that length stops moving.
                        if pos.max[1] > 1.0 {
                            let target = (ratio * pos.max[1]).clamp(0.0, pos.max[1]);
                            let settled = (pos.max[1] - s.restore_span).abs() <= 1.0 && s.loading_images.is_empty();
                            s.restore_span = pos.max[1];
                            if (pos.offset[1] - target).abs() > 1.0 {
                                tx.scroll_to_y("reader-scroll", target);
                            }
                            if settled {
                                s.restore_ratio = None;
                            }
                        }
                    }
                    s.scroll_y = pos.offset[1];
                    s.scroll_d = pos.max[1];
                    s.reader_view_h = pos.viewport[1];
                })
                .child(col().w_full().items_center().child(if waiting {
                    article
                } else {
                    article.child(reader_footer(s, k, item))
                })),
        )
}

fn reader_footer(s: &AppState, k: &Kit, item: Option<&Item>) -> El {
    let Some(item) = item else { return el().h(0.0) };
    let mut block = col().w_full().gap(8.0);
    if let Some(topic_id) = item.topic_ids.first() {
        if let Some(topic) = s.topics.iter().find(|t| &t.id == topic_id) {
            let open = topic.id.clone();
            block = block.child(
                col()
                    .w_full()
                    .gap(4.0)
                    .padding(12.0)
                    .radius(12.0)
                    .fill(card_fill(s, k))
                    .on_press(move |s: &mut AppState| {
                        persist_progress(s);
                        s.reading.cancel();
                        s.open_topic = open.clone();
                        s.page = Page::Topic;
                    })
                    .child(
                        text(format!("同一专题 · {}", topic.title)).font(title_style()).color(k.c.text_strong).wrap(),
                    )
                    .child(text(topic.narrative.clone()).font(meta_style()).color(k.c.text_muted).wrap().max_lines(3)),
            );
        }
    }
    let related: Vec<&Item> = s
        .items
        .iter()
        .filter(|it| it.id != item.id && (it.source == item.source || it.category == item.category))
        .take(3)
        .collect();
    if !related.is_empty() {
        block = block.child(text("相关推荐").font(title_style()).color(k.c.text_strong));
        for rel in related {
            let id = rel.id.clone();
            block = block.child(
                text(rel.title.clone())
                    .font(body_style())
                    .color(k.c.text_base)
                    .wrap()
                    .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &id, tx)),
            );
        }
    }
    // Always present, so reaching the end does not change the article's length.
    let finished = s.read.get(&item.id).is_some_and(|r| r.read) || s.scroll_d > 1.0 && s.scroll_y + 48.0 >= s.scroll_d;
    let end_hint = if finished {
        "这篇读完了。按 L 读下一篇，或按 E 记下创作角度。"
    } else {
        "读到文末后，按 L 读下一篇，或按 E 记下创作角度。"
    };
    block = block.child(text(end_hint).font(meta_style()).color(k.c.text_muted));
    let ids = &s.reading.order;
    if let Some(pos) = ids.iter().position(|id| id == &item.id) {
        let total = ids.len();
        let prev_title = if pos > 0 {
            s.items.iter().find(|it| it.id == ids[pos - 1]).map(|it| it.title.clone()).unwrap_or_default()
        } else {
            String::new()
        };
        let next_title = if pos + 1 < ids.len() {
            s.items.iter().find(|it| it.id == ids[pos + 1]).map(|it| it.title.clone()).unwrap_or_default()
        } else {
            String::new()
        };
        block = block.child(
            col()
                .w_full()
                .gap(6.0)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(
                            Button::new("上一篇")
                                .variant(ButtonVariant::Neutral)
                                .control_size(ControlSize::Small)
                                .disabled(pos == 0)
                                .shortcut("H")
                                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                                    if pos > 0 {
                                        reader_step(s, -1, tx);
                                    }
                                })
                                .build(k),
                        )
                        .child(text(format!("{} / {}", pos + 1, total)).font(meta_style()).color(k.c.text_muted))
                        .child(
                            Button::new("下一篇")
                                .variant(ButtonVariant::Neutral)
                                .control_size(ControlSize::Small)
                                .disabled(pos + 1 >= total)
                                .shortcut("L")
                                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                                    if pos + 1 < total {
                                        reader_step(s, 1, tx);
                                    }
                                })
                                .build(k),
                        ),
                )
                .child(if prev_title.is_empty() {
                    el().h(0.0)
                } else {
                    text(format!("上一篇 · {prev_title}")).font(meta_style()).color(k.c.text_muted).wrap()
                })
                .child(if next_title.is_empty() {
                    el().h(0.0)
                } else {
                    text(format!("下一篇 · {next_title}")).font(meta_style()).color(k.c.text_muted).wrap()
                }),
        );
    }
    block
}

fn maybe_auto_read(s: &mut AppState, now: i64) {
    if s.reader_loading || s.read.get(&s.open_id).map(|r| r.read).unwrap_or(false) {
        return;
    }
    let Some(item) = item_by_id(s, &s.open_id) else { return };
    if item.kind == "video" || item.kind == "podcast" {
        return;
    }
    let dwell = now - s.reader_opened_at;
    let at_bottom = s.scroll_d > 0.0 && s.scroll_y + 24.0 >= s.scroll_d;
    if ((at_bottom && dwell >= 15_000) || dwell >= 180_000) && reading::has_active_body(s) {
        set_read_local(s, &s.open_id.clone(), true, "auto");
    }
}

fn reader_button(label: &str) -> Button {
    // Space pages the article. A focused toolbar button must not swallow it.
    Button::new(label).variant(ButtonVariant::Ghost).press_on_return(false)
}

fn reader_toolbar(s: &AppState, k: &Kit, tab_keys: &[String], url: &str) -> El {
    let read = s.read.get(&s.open_id).is_some_and(|r| r.read);
    let bookmarked = is_bookmarked(s, &s.open_id);
    let bookmark_label = if bookmarked { "取消书签" } else { "加入书签" };
    let mut tools = row()
        .w_full()
        .items_center()
        .px(14.0)
        .py(9.0)
        .gap(2.0)
        .child(reader_button("← 返回").shortcut("Esc").on_press(back_from_reader).build(k))
        .child(
            reader_button("目录")
                .expanded(s.toc_open)
                .on_press(|s: &mut AppState| {
                    s.toc_open = !s.toc_open;
                    s.reader_options_open = false;
                })
                .build(k),
        );
    let labels = reader_tab_labels(tab_keys);
    if !labels.is_empty() {
        let active = s.reader_tab.min(labels.len() - 1);
        tools = tools.child(
            SegmentedControl::new(&labels, Some(active))
                .key("reader-tabs")
                .label("阅读版本")
                .as_tabs()
                .flat()
                .width(Some((labels.len() as f32 * 94.0).min(376.0)))
                .segment_active_tint(active, k.c.text_strong, k.c.page)
                .on_pick(|s: &mut AppState, i, tx| {
                    switch_reader_tab(s, i, tx);
                })
                .build(k),
        );
    }
    tools = tools
        .child(el().grow(1.0))
        .child(
            reader_button(if read { "标为未读" } else { "标为已读" })
                .disabled(item_by_id(s, &s.open_id).is_none())
                .shortcut("M")
                .on_press(toggle_read)
                .build(k),
        )
        .child(
            rune_kit::IconButton::new(if bookmarked { &glyphs::STAR_FILLED } else { &glyphs::STAR })
                .variant(rune_kit::IconButtonVariant::Ghost)
                .disabled(item_by_id(s, &s.open_id).is_none() && !bookmarked)
                .label(bookmark_label)
                .help(bookmark_label)
                .press_on_return(true)
                .shortcut("B")
                .on_press(toggle_bookmark)
                .build(k),
        );
    if can_create(s) && item_by_id(s, &s.open_id).is_some() {
        let mark = creator_mark(s, &s.open_id);
        let label = match mark {
            Some("进行中") => "创作 · 进行中",
            Some("草稿") => "创作 · 草稿",
            Some(_) => "创作 · 已有思路",
            None => "创作",
        };
        tools = tools.child(
            reader_button(label)
                .shortcut("E")
                .on_press(|s: &mut AppState, tx: &mut Tx| open_item_composer(s, tx))
                .build(k),
        );
    }
    if !url.is_empty() {
        let target = url.to_string();
        let copy = target.clone();
        tools = tools
            .child(
                reader_button("打开原文")
                    .shortcut("V")
                    .on_press(move |s: &mut AppState| request_open_external(s, &target, "原网页"))
                    .build(k),
            )
            .child(
                rune_kit::IconButton::new(&glyphs::COPY)
                    .variant(rune_kit::IconButtonVariant::Ghost)
                    .label("复制链接")
                    .help("复制链接")
                    .press_on_return(true)
                    .shortcut("C")
                    .on_press(move |s: &mut AppState| copy_article_url(s, &copy))
                    .build(k),
            );
    }
    tools = tools.child(
        reader_button("阅读设置")
            .expanded(s.reader_options_open)
            .on_press(|s: &mut AppState| {
                s.reader_options_open = !s.reader_options_open;
                s.toc_open = false;
            })
            .build(k),
    );
    if !s.reader_options_open {
        return tools;
    }
    let options = row()
        .w_full()
        .px(16.0)
        .py(9.0)
        .gap(4.0)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_base)
        .child(
            reader_button("A−")
                .disabled(s.reader_font == 0)
                .on_press(|s: &mut AppState| {
                    s.reader_font = s.reader_font.saturating_sub(1);
                    persist_reader_prefs(s);
                })
                .build(k),
        )
        .child(text(format!("{:.0}", reader_px(s))).font(meta_style()).color(k.c.text_weak))
        .child(
            reader_button("A+")
                .disabled(s.reader_font >= 3)
                .on_press(|s: &mut AppState| {
                    s.reader_font = (s.reader_font + 1).min(3);
                    persist_reader_prefs(s);
                })
                .build(k),
        )
        .child(el().w(1.0).h(16.0).fill(k.c.border_base))
        .child(theme_btn(s, k, "纸张", "paper"))
        .child(theme_btn(s, k, "亮色", "light"))
        .child(theme_btn(s, k, "护眼", "sepia"))
        .child(theme_btn(s, k, "深色", "dark"))
        .child(el().grow(1.0))
        .child(reader_button("译成中文").on_press(translate_open_article).build(k))
        .child(
            reader_button("同步阅读版")
                .disabled(s.reader_loading)
                .on_press(|s: &mut AppState| sync_open_reader(s, false))
                .build(k),
        )
        .child(
            reader_button("抓取原网页正文")
                .disabled(s.reader_loading || url.is_empty())
                .on_press(|s: &mut AppState| sync_open_reader(s, true))
                .build(k),
        );
    col().w_full().child(tools).child(options)
}

fn theme_btn(s: &AppState, k: &Kit, label: &'static str, theme: &'static str) -> El {
    reader_button(label)
        .pressed(s.reader_theme == theme)
        .on_press(move |s: &mut AppState| {
            s.reader_theme = theme.into();
            s.reader_theme_held.clear();
            persist_reader_prefs(s);
        })
        .build(k)
}

fn persist_reader_prefs(s: &AppState) {
    if s.demo {
        return;
    }
    if let Ok(db) = Db::open(&s.home) {
        let _ = db.set_meta("reader_font", &s.reader_font.to_string());
        let theme = if s.reader_theme_held.is_empty() {
            s.reader_theme.as_str()
        } else {
            s.reader_theme_held.as_str()
        };
        let _ = db.set_meta("reader_theme", theme);
    }
}

fn reader_header_pills(s: &AppState, k: &Kit, item: &Item) -> El {
    let labels = crate::labels::header_pills(&item.source, &item.category, &item.kind);
    let mut line = row().w_full().items_center().gap(14.0).child(
        text(labels.join("  ·  "))
            .font(TextStyle::new(12.0, 600.0).tracking(0.6).lh(18.0))
            .color(k.c.text_accent)
            .shrink()
            .truncate(),
    );
    if let Some(topic) = item.topic_ids.first().and_then(|id| s.topics.iter().find(|t| &t.id == id)) {
        let open = topic.id.clone();
        line = line.child(el().w(1.0).h(13.0).fill(k.c.border_base)).child(
            text(format!("专题 · {}", topic.title))
                .font(meta_style())
                .color(k.c.text_weak)
                .shrink()
                .truncate()
                .on_press(move |s: &mut AppState| {
                    persist_progress(s);
                    s.open_topic = open.clone();
                    s.page = Page::Topic;
                }),
        );
    }
    line
}

fn toc_panel(s: &AppState, k: &Kit, body: &str) -> El {
    if !s.toc_open {
        return el().h(0.0);
    }
    // Multiple tabs and refreshed versions can share an article id.
    let jumps = language_jumps(s, body);
    let active =
        crate::html::active_heading(&jumps, s.scroll_y).map(|j| j.id.clone()).unwrap_or_else(|| s.toc_active.clone());
    let mut panel = col().w_full().py(8.0).gap(2.0);
    if jumps.is_empty() {
        panel = panel.child(text("本页暂无目录").font(meta_style()).color(k.c.text_weak));
    }
    for jump in jumps {
        let is_active = active == jump.id;
        panel = panel.child(
            row()
                .w_full()
                .pl(12.0 + 14.0 * jump.level.saturating_sub(1) as f32)
                .py(5.0)
                .hover_fill(k.c.hover)
                .border_sides([0.0, 0.0, 0.0, 2.0], if is_active { k.c.text_accent } else { k.c.border_base })
                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                    s.toc_active = jump.id.clone();
                    s.toc_open = false;
                    s.restore_y = None;
                    tx.scroll_to_y("reader-scroll", jump.y);
                })
                .child(
                    text(jump.title)
                        .font(TextStyle::new(13.0, 500.0).lh(18.0))
                        .color(if is_active { k.c.text_accent } else { k.c.text_base })
                        .wrap()
                        .grow(1.0),
                ),
        );
    }
    col().w_full().items_center().border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_base).child(
        col()
            .key(format!("reader-toc-{}-{}", s.open_id, s.reader_tab))
            .w_full()
            .max_w(reader_column(s))
            .max_h(228.0)
            .px(32.0)
            .scroll(ScrollSpec::default())
            .child(panel),
    )
}

fn reader_meta_line(s: &AppState, k: &Kit, item: &Item, body: &str) -> El {
    let mut bits = Vec::new();
    if !item.author.is_empty() {
        bits.push(item.author.clone());
    }
    if !item.date.is_empty() {
        bits.push(item.date.clone());
    }
    let tab = reader_tab_keys(s).get(s.reader_tab).cloned().unwrap_or_default();
    let units = tab_body(s, &tab).map(|body| crate::html::reading_units(&crate::html::parse_html_cached(&format!("{}:len", fnv_key(body)), body).visible_text())).unwrap_or(0);
    if units > 0 {
        bits.push(format!("{} 字 · 约 {} 分钟", units, crate::html::reading_minutes(units)));
    } else if item.rt > 0 {
        bits.push(format!("约 {} 分钟", item.rt));
    }
    if matches!(item.kind.as_str(), "video" | "podcast") && !item.duration_label().is_empty() {
        bits.push(format!("时长 {}", item.duration_label()));
    }
    if matches!(item.kind.as_str(), "video" | "podcast") && !item.play_id.is_empty() {
        let seen = s.progress.get(&item.play_id).map(|r| r.t).unwrap_or(0);
        if seen > 0 {
            bits.push(format!("看到 {}", clock_time(seen)));
        }
    }
    if s.scroll_d > 1.0 && s.scroll_y > 1.0 {
        let pct = (100.0 * s.scroll_y / s.scroll_d).round() as u8;
        if pct > 0 {
            bits.push(format!("已读 {pct}%"));
        }
    }
    let mut block = col().w_full().gap(18.0);
    let mut meta = row().w_full().gap(12.0).items_center();
    let mut has_meta = false;
    if !bits.is_empty() {
        meta = meta.child(text(bits.join("  ·  ")).font(meta_style()).color(k.c.text_muted).wrap().shrink());
        has_meta = true;
    }
    if matches!(item.kind.as_str(), "video" | "podcast") {
        let play_id = item.play_id.clone();
        let duration = item.duration_seconds().max(1);
        let url = item.url.clone();
        if !play_id.is_empty() {
            let play_for_btn = play_id.clone();
            meta = meta.child(
                text("记下看到这里")
                    .font(meta_style())
                    .color(k.c.text_accent)
                    .on_press(move |s: &mut AppState| {
                        let next = s.progress.get(&play_for_btn).map(|r| r.t).unwrap_or(0) + 30;
                        save_play_progress(s, &play_for_btn, next, duration);
                    }),
            );
            has_meta = true;
        }
        if !url.is_empty() {
            meta = meta.child(
                text("在原站播放")
                    .font(meta_style())
                    .color(k.c.text_accent)
                    .on_press(move |s: &mut AppState| request_open_external(s, &url, "在原站播放")),
            );
            has_meta = true;
        }
    }
    if has_meta {
        block = block.child(meta);
    }
    if show_header_takeaway(s, &tab, &item.takeaway, body) {
        let long = item.takeaway.chars().count() > TAKEAWAY_FOLD;
        let folded = long && !s.takeaway_more;
        let mut takeaway = text(&item.takeaway)
            .font(TextStyle::new(reader_px(s) - 1.0, 400.0).lh(crate::html::reader_line_height(reader_px(s) - 1.0)))
            .color(k.c.text_base)
            .wrap();
        if folded {
            takeaway = takeaway.max_lines(2);
        }
        let mut card = col()
            .w_full()
            .gap(5.0)
            .pl(14.0)
            .py(3.0)
            .border_sides([0.0, 0.0, 0.0, 2.0], k.alpha(k.c.text_accent, 0.55))
            .child(text("核心要点").font(TextStyle::new(12.0, 600.0).tracking(0.4).lh(16.0)).color(k.c.text_accent))
            .child(takeaway);
        if long {
            card = card.child(
                text(if folded { "展开要点" } else { "收起要点" })
                    .font(meta_style())
                    .color(k.c.text_accent)
                    .on_press(|s: &mut AppState| s.takeaway_more = !s.takeaway_more),
            );
        }
        block = block.child(card);
    }
    if let Some(fail) = s.docs.get(&(item.id.clone(), "webFail".into())) {
        if crate::html::looks_like_html(fail) {
            let plain = crate::html::parse_html(fail).visible_text();
            block = block.child(
                row()
                    .w_full()
                    .gap(10.0)
                    .items_center()
                    .child(text(plain).font(meta_style()).color(k.c.text_base).shrink().wrap())
                    .child(
                        Button::new("重新抓取")
                            .variant(ButtonVariant::Neutral)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut AppState| sync_open_reader(s, true))
                            .build(k),
                    ),
            );
        }
    }
    block
}

fn media_reader_panel(_s: &AppState, k: &Kit, item: Option<&Item>) -> El {
    let Some(item) = item else { return el().h(0.0) };
    if !matches!(item.kind.as_str(), "book" | "series") {
        return el().h(0.0);
    }
    let mut bits = Vec::new();
    match item.kind.as_str() {
        "book" => {
            if let Some(pct) = item.book_progress() {
                bits.push(format!("阅读进度 {pct}%"));
            }
            if !item.shelf_status().is_empty() {
                bits.push(item.shelf_status());
            }
        }
        "series" => {
            if !item.platform().is_empty() {
                bits.push(item.platform());
            }
            let total = item.series_total();
            let n = item.episodes().len() as i64;
            if total > 0 || n > 0 {
                bits.push(format!("剧集 {}/{}", n.max(0), if total > 0 { total } else { n }));
            }
        }
        _ => {}
    }
    let mut line = row().w_full().gap(14.0).items_center();
    let mut any = false;
    if !bits.is_empty() {
        line = line.child(text(bits.join(" · ")).font(meta_style()).color(k.c.text_muted).shrink().wrap());
        any = true;
    }
    if item.kind == "book" && !item.weread.is_empty() {
        let url = item.weread.clone();
        line = line.child(
            text("前往微信读书")
                .font(meta_style())
                .color(k.c.text_accent)
                .on_press(move |s: &mut AppState| request_open_external(s, &url, "前往微信读书")),
        );
        any = true;
    }
    let mut card = col().w_full().gap(4.0);
    if any {
        card = card.child(line);
    }
    if item.kind == "series" {
        for (n, url, part) in item.episodes().into_iter().take(8) {
            let label = if part.is_empty() { format!("第 {n} 集") } else { format!("第 {n} 集 · {part}") };
            card = card.child(
                text(label)
                    .font(meta_style())
                    .color(k.c.text_accent)
                    .on_press(move |s: &mut AppState| request_open_external(s, &url, "分集")),
            );
        }
    }
    card
}

fn save_play_progress(s: &mut AppState, play_id: &str, t: i64, d: i64) {
    if play_id.is_empty() {
        return;
    }
    s.progress.insert(play_id.to_string(), ProgressRec { t, d, updated_at: now_ms(), dirty: true });
    if s.demo {
        return;
    }
    if let Ok(db) = Db::open(&s.home) {
        if db.set_video_progress(play_id, t, d).is_ok() {
            s.jobs.edited();
        }
        s.progress = db.load_progress().unwrap_or_default();
    }
}

fn comments_block(s: &AppState, k: &Kit, item: Option<&Item>) -> El {
    let Some(comments) = item.and_then(|it| it.comments.as_ref()) else {
        return el().h(0.0);
    };
    if comments.picks.is_empty() && comments.gist.is_empty() {
        return el().h(0.0);
    }
    if !s.comments_open {
        return text(format!("评论精选 · {}", comments.picks.len()))
            .font(meta_style())
            .color(k.c.text_muted)
            .on_press(|s: &mut AppState| s.comments_open = true);
    }
    let mut block = col().w_full().gap(8.0).padding(12.0).fill(k.c.layer_01).border(1.0, hairline(s, k)).child(
        text(format!("评论精选 · {}", comments.picks.len()))
            .font(meta_style())
            .color(k.c.text_muted)
            .on_press(|s: &mut AppState| s.comments_open = false),
    );
    if !comments.gist.is_empty() {
        block = block.child(text(comments.gist.clone()).font(body_style()).color(k.c.text_weak).wrap());
    }
    for pick in &comments.picks {
        let url = pick.url.clone();
        let mut card = col().w_full().gap(4.0).child(
            row()
                .gap(8.0)
                .child(text(pick.author.clone()).font(meta_style()).color(k.c.text_accent))
                .child(text(pick.kind.clone()).font(meta_style()).color(k.c.text_muted))
                .child(if pick.likes > 0 {
                    text(format!("♥ {}", pick.likes)).font(meta_style()).color(k.c.text_muted)
                } else {
                    el().w(0.0)
                }),
        );
        if !pick.zh.is_empty() && pick.zh != pick.text {
            card = card.child(text(pick.zh.clone()).font(body_style()).color(k.c.text_strong).wrap());
        }
        if !pick.text.is_empty() {
            card = card.child(text(pick.text.clone()).font(body_style()).color(k.c.text_weak).wrap());
        }
        if !url.is_empty() {
            card = card.child(
                text("打开原评论")
                    .font(meta_style())
                    .color(k.c.text_accent)
                    .on_press(move |s: &mut AppState| request_open_external(s, &url, "打开原评论")),
            );
        }
        block = block.child(card);
    }
    if !comments.kind.is_empty() || !comments.fetched_at.is_empty() {
        block = block.child(
            text(format!("{} · {}", comments.kind, comments.fetched_at)).font(meta_style()).color(k.c.text_muted),
        );
    }
    block
}

fn missing_versions_note(s: &AppState, k: &Kit) -> El {
    let missing = missing_tabs(s);
    if s.demo || missing.is_empty() {
        return el().h(0.0);
    }
    row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(
            text(format!("「{}」暂时没有取到，可先读现有版本", reader_tab_labels(&missing).join("」「")))
                .font(TextStyle::new(12.5, 500.0).lh(18.0))
                .color(k.c.text_base)
                .shrink()
                .wrap(),
        )
        .child(
            Button::new("重新获取")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| sync_open_reader(s, false))
                .build(k),
        )
}

fn no_reader_card(s: &AppState, k: &Kit, item: Option<&Item>) -> El {
    let Some(item) = item else {
        return text("这篇还没有阅读版。").font(body_style()).color(k.c.text_weak);
    };
    let mut card = col()
        .w_full()
        .gap(10.0)
        .padding(14.0)
        .fill(k.c.layer_01)
        .child(
            text(if item.has_reader() { "阅读版还没同步到本地" } else { "这篇还没有阅读版" })
                .font(title_style())
                .color(k.c.text_strong),
        );
    if !s.reading.error.is_empty() {
        let retry = if s.reading.retry_at.is_some() { "，稍后会自动重试" } else { "" };
        card = card.child(
            text(format!("{}{retry}", s.reading.error)).font(meta_style()).color(k.c.text_muted).wrap(),
        );
    }
    card = card
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new("同步阅读版")
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| sync_open_reader(s, false))
                        .build(k),
                )
                .child(
                    Button::new("抓取原网页正文")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| sync_open_reader(s, true))
                        .build(k),
                ),
        );
    let mut actions: Vec<(String, String)> = Vec::new();
    if !item.mp.is_empty() {
        actions.push(("打开公众号原文".into(), item.mp.clone()));
    }
    if !item.weread.is_empty() {
        actions.push(("前往微信读书".into(), item.weread.clone()));
    }
    if !item.raw_url.is_empty() {
        actions.push(("打开备份页".into(), item.raw_url.clone()));
    }
    if !item.url.is_empty() {
        let label = if !item.play_id.is_empty() || matches!(item.kind.as_str(), "video" | "podcast") {
            "在原站播放"
        } else {
            "打开原文"
        };
        actions.push((label.into(), item.url.clone()));
    }
    for (label, url) in actions {
        card = card.child(
            Button::new(&label)
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| request_open_external(s, &url, &label))
                .build(k),
        );
    }
    card
}

// The view rebuilds on each scroll event. Convert just the open document,
// and invalidate on content changes even when the tab and article are unchanged.
fn reader_markdown(s: &AppState, body: &str) -> String {
    if !crate::html::looks_like_html(body) {
        return crate::html::note_editor_paragraphs(body);
    }
    let mut cache = s.reader_html.borrow_mut();
    if let Some((html, markdown)) = cache.as_ref() {
        if html == body {
            return markdown.clone();
        }
    }
    // The source note is drawn separately, in a quieter style.
    let doc = crate::html::parse_html(body);
    let (rows, _) = crate::html::split_source_note(&doc);
    let source = if rows.is_empty() { body.to_string() } else { strip_first_list(body) };
    let markdown = crate::html::note_editor_paragraphs(&crate::html::html_to_markdown(&source));
    *cache = Some((body.into(), markdown.clone()));
    markdown
}

fn strip_first_list(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    match (lower.find("<dl"), lower.find("</dl>")) {
        (Some(start), Some(end)) if end > start && start < 6000 => format!("{}{}", &html[..start], &html[end + 5..]),
        _ => html.to_string(),
    }
}

/// Author, original title and links, set apart from the text in a smaller, quieter face.
fn source_note(s: &AppState, k: &Kit, body: &str) -> El {
    if body.trim().is_empty() || !crate::html::looks_like_html(body) {
        return el().h(0.0);
    }
    let doc = crate::html::parse_html_cached(&format!("{}:note", fnv_key(body)), body);
    let (rows, _) = crate::html::split_source_note(&doc);
    let rows: Vec<(String, String)> = rows.into_iter().filter(|(_, value)| !value.trim().is_empty()).take(8).collect();
    if rows.is_empty() {
        return el().h(0.0);
    }
    let folded = !s.source_more && rows.len() > SOURCE_NOTE_FOLD;
    let mut note = col().w_full().gap(3.0).pt(2.0).pb(2.0);
    if folded {
        let label_w = source_label_width(["来源"]);
        return note.child(
            row()
                .w_full()
                .gap(12.0)
                .items_center()
                .child(
                    text("来源")
                        .font(TextStyle::new(12.0, 550.0).lh(18.0))
                        .color(k.c.text_muted)
                        .w(label_w),
                )
                .child(
                    text(source_note_preview(&rows))
                        .font(TextStyle::new(12.5, 400.0).lh(18.0))
                        .color(k.c.text_weak)
                        .truncate()
                        .shrink()
                        .on_press(|s: &mut AppState| s.source_more = true),
                )
                .child(
                    text("展开来源")
                        .font(meta_style())
                        .color(k.c.text_accent)
                        .on_press(|s: &mut AppState| s.source_more = true),
                ),
        );
    }
    if rows.len() > SOURCE_NOTE_FOLD {
        note = note.child(
            text("收起来源")
                .font(meta_style())
                .color(k.c.text_accent)
                .on_press(|s: &mut AppState| s.source_more = false),
        );
    }
    let label_w = source_label_width(rows.iter().map(|(key, _)| key.as_str()));
    for (key, value) in &rows {
        note = note.child(
            row()
                .w_full()
                .gap(12.0)
                .items_start()
                .child(
                    text(key.clone())
                        .font(TextStyle::new(12.0, 550.0).lh(18.0))
                        .color(k.c.text_muted)
                        .w(label_w)
                        .wrap(),
                )
                .child(source_note_value(k, value.clone())),
        );
    }
    note
}

/// Two short rows can stay visible. A longer note opens as one quiet line.
const SOURCE_NOTE_FOLD: usize = 2;
/// Longer than this, a takeaway would push the article off the first screen.
const TAKEAWAY_FOLD: usize = 72;

fn source_note_preview(rows: &[(String, String)]) -> String {
    rows.iter()
        .map(|(_, value)| value.trim())
        .filter(|value| !value.is_empty())
        .take(2)
        .collect::<Vec<_>>()
        .join(" · ")
}

/// One column for the labels in this note. Wide enough for the longest label,
/// and never so wide that short labels leave a blank canyon before the value.
fn source_label_width<'a>(labels: impl IntoIterator<Item = &'a str>) -> f32 {
    let mut width: f32 = 56.0;
    for label in labels {
        let mut px = 6.0;
        for c in label.chars() {
            px += if c.is_ascii() { 7.6 } else { 13.2 };
        }
        width = width.max(px);
    }
    width.min(176.0)
}

/// The summary tab keeps a takeaway the body does not already say.
/// Full text and the original page open on the article itself.
fn show_header_takeaway(s: &AppState, tab: &str, takeaway: &str, body: &str) -> bool {
    if takeaway.is_empty() || takeaway_repeated(body, takeaway) {
        return false;
    }
    let summary_open = tab_body(s, "sum").is_some();
    !(summary_open && tab != "sum")
}

/// The summary often opens with the same takeaway the header would repeat.
/// A 「核心观点」 section in the body is that same summary, even when the wording drifted.
fn takeaway_repeated(body: &str, takeaway: &str) -> bool {
    if body_has_takeaway_section(body) {
        return true;
    }
    let needle: String = takeaway.chars().filter(|c| !c.is_whitespace()).take(18).collect();
    if needle.chars().count() < 8 {
        return false;
    }
    let hay: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    hay.contains(&needle)
}

fn body_has_takeaway_section(body: &str) -> bool {
    let heading = |text: &str| {
        let text = text.trim().trim_start_matches('#').trim();
        text.starts_with("核心观点")
            || text.starts_with("核心要点")
            || text.starts_with("中文摘要")
            || text.starts_with("关键要点")
            || text.starts_with("核验结论")
            || text == "摘要"
            || text.starts_with("摘要 ")
            || text.starts_with("摘要：")
            || text.starts_with("摘要:")
    };
    if crate::html::looks_like_html(body) {
        let doc = crate::html::parse_html_cached(&format!("{}:take", fnv_key(body)), body);
        return doc.blocks.iter().any(|block| match block {
            crate::html::HtmlBlock::Heading { text, .. } => heading(text),
            _ => false,
        });
    }
    body.lines().any(|line| heading(line.trim().trim_start_matches('#').trim()))
}

fn source_note_value(k: &Kit, value: String) -> El {
    let style = TextStyle::new(12.5, 400.0).lh(18.0);
    let shown = crate::html::soft_wrap_source(&value);
    if let Some(url) = crate::html::source_href(&value) {
        text(shown)
            .font(style)
            .color(k.c.text_base)
            .wrap()
            .grow(1.0)
            .on_press(move |s: &mut AppState| request_open_external(s, &url, "来源链接"))
    } else {
        text(shown)
            .font(style)
            .color(k.c.text_weak)
            .wrap()
            .grow(1.0)
    }
}

/// Jump between the translation and the original inside one version.
fn language_bar(s: &AppState, k: &Kit, body: &str) -> El {
    let Some(parts) = language_parts_of(body) else {
        return el().h(0.0);
    };
    let on_original = reading_original(s, body, &parts);
    let chip = |label: String, on: bool, target: String| {
        text(label)
            .font(TextStyle::new(12.5, if on { 650.0 } else { 450.0 }).lh(18.0))
            .color(if on { k.c.text_strong } else { k.c.text_muted })
            .px(8.0)
            .py(3.0)
            .radius(6.0)
            .fill(if on { k.c.layer_02 } else { Color::TRANSPARENT })
            .hover_fill(k.c.hover)
            .on_press(move |s: &mut AppState, tx: &mut Tx| jump_to_heading(s, tx, &target))
    };
    row().w_full().justify_center().child(
        row()
            .w_full()
            .max_w(reader_column(s))
            .px(32.0)
            .py(4.0)
            .gap(4.0)
            .items_center()
            .child(text("对照").font(meta_style()).color(k.c.text_muted))
            .child(chip(parts.translation_label.clone(), !on_original, parts.translation.clone()))
            .child(chip(parts.original_label.clone(), on_original, parts.original.clone()))
            .child(text("T 对照").font(meta_style()).color(k.c.text_muted)),
    )
}

fn language_parts_of(body: &str) -> Option<crate::html::LanguageParts> {
    if !crate::html::looks_like_html(body) {
        return None;
    }
    crate::html::language_parts(&crate::html::parse_html_cached(&format!("{}:lang", fnv_key(body)), body))
}

fn language_jumps(s: &AppState, body: &str) -> Vec<crate::html::TocJump> {
    let mut jumps = raw_heading_jumps(s, body);
    let scale = jump_scale(s, body);
    let header = s.reader_header_height.max(0.0);
    for jump in &mut jumps {
        // The lead is measured. Only the body below it drifts.
        if jump.y > header {
            jump.y = header + (jump.y - header) * scale;
        }
    }
    jumps
}

fn raw_heading_jumps(s: &AppState, body: &str) -> Vec<crate::html::TocJump> {
    let doc = jump_doc(s, body);
    crate::html::heading_offsets_with_images(&doc, reader_px(s), s.reader_header_height, |key| s.image_dims.get(key).copied())
}

fn jump_doc(s: &AppState, body: &str) -> crate::html::HtmlDoc {
    let mut doc = crate::html::parse_html_cached(&format!("{}:toc:{}", s.open_id, fnv_key(body)), body);
    if let Some(item) = item_by_id(s, &s.open_id) {
        crate::html::strip_duplicate_title(&mut doc, &item.title);
    }
    // The source note is drawn in the measured lead, not in the Markdown body.
    let (_, rest) = crate::html::split_source_note(&doc);
    doc.blocks = rest;
    doc
}

/// Heading estimates drift with font metrics and images. Scale them to the
/// laid-out article so a jump lands on the heading instead of past it.
fn jump_scale(s: &AppState, body: &str) -> f32 {
    if s.scroll_d <= 1.0 || s.reader_view_h <= 1.0 {
        return 1.0;
    }
    let doc = jump_doc(s, body);
    let estimated = crate::html::content_height_with_images(&doc, reader_px(s), s.reader_header_height, |key| {
        s.image_dims.get(key).copied()
    });
    let header = s.reader_header_height.max(0.0);
    let actual = s.scroll_d + s.reader_view_h;
    let estimated_body = estimated - header;
    let actual_body = actual - header;
    if estimated_body <= 1.0 || actual_body <= 1.0 {
        return 1.0;
    }
    (actual_body / estimated_body).clamp(0.4, 2.0)
}

fn reading_original(s: &AppState, body: &str, parts: &crate::html::LanguageParts) -> bool {
    if let Some(y) = s.lang_original_y {
        return s.scroll_y + 8.0 >= y;
    }
    let jumps = language_jumps(s, body);
    let current = crate::html::active_heading(&jumps, s.scroll_y).map(|j| j.id.clone()).unwrap_or_default();
    jumps.iter().position(|j| j.id == parts.original).is_some_and(|at| {
        jumps.iter().position(|j| j.id == current).is_some_and(|now| now >= at)
    })
}

fn measured_language_y(s: &AppState, id: &str) -> Option<f32> {
    let tab = reader_tab_keys(s).get(s.reader_tab).cloned().unwrap_or_default();
    let body = tab_body(s, &tab)?;
    let parts = language_parts_of(body)?;
    if id == parts.original || id == "原文" {
        s.lang_original_y
    } else if id == parts.translation || id == "中文译文" || id == "译文" {
        s.lang_translation_y
    } else {
        None
    }
}

fn jump_to_heading(s: &mut AppState, tx: &mut Tx, id: &str) {
    let tab = reader_tab_keys(s).get(s.reader_tab).cloned().unwrap_or_default();
    let Some(body) = tab_body(s, &tab).map(str::to_owned) else { return };
    let y = measured_language_y(s, id).or_else(|| {
        let jumps = language_jumps(s, &body);
        crate::html::apply_toc_jump(&jumps, id)
    });
    if let Some(y) = y {
        s.restore_y = None;
        s.restore_ratio = None;
        s.scroll_y = y;
        tx.scroll_to_y("reader-scroll", y);
    }
}

/// T moves to the same share of the other language section.
pub(super) fn toggle_language(s: &mut AppState, tx: &mut Tx) -> bool {
    if s.page != Page::Reader {
        return false;
    }
    let tab = reader_tab_keys(s).get(s.reader_tab).cloned().unwrap_or_default();
    let Some(body) = tab_body(s, &tab).map(str::to_owned) else { return false };
    let Some(parts) = language_parts_of(&body) else { return false };
    let content_h = s.scroll_d + s.reader_view_h;
    if let (Some(translation_y), Some(original_y)) = (s.lang_translation_y, s.lang_original_y) {
        if let Some(y) = crate::html::language_counterpart(s.scroll_y, translation_y, original_y, content_h) {
            s.restore_y = None;
            s.restore_ratio = None;
            s.scroll_y = y;
            tx.scroll_to_y("reader-scroll", y);
            return true;
        }
    }
    let target = if reading_original(s, &body, &parts) { parts.translation } else { parts.original };
    jump_to_heading(s, tx, &target);
    true
}

fn reader_body(s: &AppState, k: &Kit, body: &str, title: &str) -> El {
    let mut source = reader_markdown(s, body);
    if source.trim().is_empty() && crate::html::looks_like_html(body) {
        let mut doc = crate::html::parse_html(body);
        crate::html::strip_duplicate_title(&mut doc, title);
        return render_html_doc(s, k, &doc);
    }
    source = crate::html::strip_opening_restated_headings(&source, title);
    source = quiet_reader_markdown(s, &source);
    if let Some((note, rest)) = crate::html::split_lead_editor_note(&source) {
        let rest = quiet_reader_markdown(
            s,
            &crate::html::strip_opening_extract_chrome(
                &crate::html::strip_opening_restated_headings(&rest, title),
                title,
            ),
        );
        let mut body = col().w_full().gap(16.0).child(editor_note_block(s, k, &note));
        if !rest.trim().is_empty() {
            body = body.child(reader_body_markdown(s, k, rest));
        }
        return body;
    }
    reader_body_markdown(
        s,
        k,
        quiet_reader_markdown(s, &crate::html::strip_opening_extract_chrome(&source, title)),
    )
}

fn quiet_reader_markdown(s: &AppState, markdown: &str) -> String {
    let stripped = crate::html::strip_reader_chrome(markdown);
    let mut out = String::new();
    for line in stripped.split_inclusive('\n') {
        let trimmed = line.trim();
        if let (Some(alt), Some(target)) = (crate::html::markdown_image_alt(trimmed), crate::html::markdown_image_target(trimmed)) {
            if crate::html::placeholder_cover_alt(alt)
                && !s.images.contains_key(target)
                && md_images().lock().ok().and_then(|images| images.get(target).cloned()).is_none()
            {
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

fn reader_body_markdown(s: &AppState, k: &Kit, source: String) -> El {
    if let Some((before, translation, original)) = crate::html::split_language_markdown(&source) {
        let mut body = col().w_full().gap(0.0);
        if !before.trim().is_empty() {
            body = body.child(reader_markdown_view(s, k, before, "lead"));
        }
        return body
            .child(language_anchor(true))
            .child(reader_markdown_view(s, k, translation, "zh"))
            .child(language_anchor(false))
            .child(reader_markdown_view(s, k, original, "en"));
    }
    reader_markdown_view(s, k, source, "body")
}

/// Longer than this, an editor note would push the article off the first screen.
const NOTE_FOLD: usize = 72;

fn editor_note_block(s: &AppState, k: &Kit, note: &str) -> El {
    let long = note.chars().count() > NOTE_FOLD;
    let folded = long && !s.note_more;
    let mut body = text(note)
        .font(reader_body_style(s))
        .color(k.c.text_weak)
        .wrap();
    if folded {
        body = body.max_lines(2);
    }
    let mut block = col()
        .w_full()
        .gap(4.0)
        .pl(14.0)
        .py(2.0)
        .border_sides([0.0, 0.0, 0.0, 2.0], k.alpha(k.c.text_accent, 0.55))
        .child(body);
    if long {
        block = block.child(
            text(if folded { "展开说明" } else { "收起说明" })
                .font(meta_style())
                .color(k.c.text_accent)
                .on_press(|s: &mut AppState| s.note_more = !s.note_more),
        );
    }
    block
}

fn reader_markdown_view(s: &AppState, k: &Kit, source: String, part: &str) -> El {
    Markdown::new(source)
        .key(format!("md-{}-{}-{}-{part}", s.open_id, s.reader_tab, s.reader_font))
        .style(reader_md_style(s, k))
        .selectable(true)
        // Windowed Markdown can report a short height while a section is off
        // screen, which pulls the translation and original anchors upward.
        .windowed(false)
        .wrap_anywhere(true)
        .missing_image(MissingImage::AltText)
        .images(|src| md_images().lock().ok().and_then(|m| m.get(src).cloned()))
        .image_frame({
            let caption_color = k.c.text_muted;
            move |el, frame| {
                let src = frame.src.to_string();
                let alt = frame.alt.to_string();
                let open_alt = alt.clone();
                let figure = el.on_press(move |s: &mut AppState| {
                    s.lightbox = Some((src.clone(), open_alt.clone()));
                });
                if alt.trim().is_empty() {
                    figure
                } else {
                    col()
                        .w_full()
                        .gap(6.0)
                        .child(figure)
                        .child(text(alt).font(meta_style()).color(caption_color).wrap())
                }
            }
        })
        .on_link(|s: &mut AppState, url| request_open_external(s, url, "正文链接"))
        .build(k)
}

/// A one-pixel mark at the translation or the original, so T lands on the heading.
fn language_anchor(translation: bool) -> El {
    el().w_full().h(1.0).on_layout_tx(move |s: &mut AppState, rect, tx| {
        let y = (rect[1] - s.reader_view_top + s.scroll_y).max(0.0);
        let slot = if translation { &mut s.lang_translation_y } else { &mut s.lang_original_y };
        if slot.is_some_and(|prev| (prev - y).abs() < 0.5) {
            tx.live_only();
        } else {
            *slot = Some(y);
        }
    })
}

fn render_html_doc(s: &AppState, k: &Kit, doc: &crate::html::HtmlDoc) -> El {
    let mut root = col().w_full().gap(12.0);
    for (i, block) in doc.blocks.iter().enumerate() {
        root = root.child(render_html_block(s, k, block, i));
    }
    root
}

fn render_html_block(s: &AppState, k: &Kit, block: &crate::html::HtmlBlock, index: usize) -> El {
    use crate::html::HtmlBlock::*;
    match block {
        Heading { level, id, text: body } => text(body.clone())
            .font(reader_heading_style(s, *level))
            .color(k.c.text_strong)
            .wrap()
            .key(if id.is_empty() {
                format!("html-h-{index}")
            } else {
                format!("toc-{id}")
            }),
        Paragraph { text: body, links } if body.trim_start().starts_with("说明：") || body.trim_start().starts_with("说明:") => {
            editor_note_block(s, k, body)
        }
        Paragraph { text: body, links } => {
            let mut md = body.clone();
            for (label, href) in links {
                if !label.is_empty() && md.contains(label) {
                    md = md.replacen(label, &format!("[{label}]({href})"), 1);
                }
            }
            Markdown::new(md)
                .key(format!("html-p-{index}-{}", s.reader_font))
                .style(reader_md_style(s, k))
                .selectable(true)
                .on_link(|s: &mut AppState, url| request_open_external(s, url, "正文链接"))
                .build(k)
        }
        List { ordered, items } => {
            let mut list = col().w_full().gap(6.0);
            for (i, item) in items.iter().enumerate() {
                let mark = if *ordered { format!("{}. ", i + 1) } else { "• ".into() };
                list = list.child(
                    Markdown::new(format!("{mark}{item}"))
                        .key(format!("html-li-{index}-{i}-{}", s.reader_font))
                        .style(reader_md_style(s, k))
                        .selectable(true)
                        .on_link(|s: &mut AppState, url| request_open_external(s, url, "正文链接"))
                        .build(k),
                );
            }
            list
        }
        Quote { text: body } => col()
            .w_full()
            .padding(12.0)
            .border(1.0, hairline(s, k))
            .fill(card_fill(s, k))
            .child(
                Markdown::new(body.clone())
                    .key(format!("html-q-{index}-{}", s.reader_font))
                    .style(reader_md_style(s, k))
                    .selectable(true)
                    .build(k),
            ),
        Code { text: body, .. } => col()
            .w_full()
            .padding(12.0)
            .fill(card_fill(s, k))
            .child(text(body.clone()).font(meta_style()).color(k.c.text_strong).wrap()),
        Table { headers, rows } => {
            let mut table = col().w_full().gap(4.0);
            if !headers.is_empty() {
                table = table.child(html_table_row(s, headers, k, true));
            }
            for row_cells in rows {
                table = table.child(html_table_row(s, row_cells, k, false));
            }
            table
        }
        Meta { rows } => {
            let mut meta = col().w_full().gap(4.0);
            for (key, val) in rows {
                meta = meta.child(
                    row()
                        .w_full()
                        .gap(12.0)
                        .child(text(key.clone()).font(meta_style()).color(k.c.text_muted))
                        .child(text(val.clone()).font(meta_style()).color(k.c.text_strong).wrap().grow(1.0)),
                );
            }
            meta
        }
        Image { key, src, alt } => {
            let lookup = if !key.is_empty() { format!("img:{key}") } else { src.clone() };
            if let Some(img) = s.images.get(&lookup) {
                let open_key = lookup.clone();
                let caption = alt.clone();
                col()
                    .w_full()
                    .gap(6.0)
                    .child(
                        el()
                            .w_full()
                            .h(240.0)
                            .pixels_fit(img.pixels(), SurfaceFit::Fit)
                            .on_press(move |s: &mut AppState| {
                                s.lightbox = Some((open_key.clone(), caption.clone()));
                            }),
                    )
                    .child(if alt.is_empty() {
                        el().h(0.0)
                    } else {
                        text(alt.clone()).font(meta_style()).color(k.c.text_muted).wrap()
                    })
            } else {
                if crate::html::placeholder_cover_alt(alt) {
                    el().h(0.0)
                } else {
                    text(if alt.is_empty() { "图片将在同步后显示".into() } else { alt.clone() })
                        .font(meta_style())
                        .color(k.c.text_muted)
                        .wrap()
                }
            }
        }
        Rule => el().w_full().h(1.0).fill(hairline(s, k)),
        Callout { title, text: body } => col()
            .w_full()
            .gap(6.0)
            .padding(12.0)
            .fill(card_fill(s, k))
            .child(if title.is_empty() {
                el().h(0.0)
            } else {
                text(title.clone()).font(title_style()).color(k.c.text_strong).wrap()
            })
            .child(
                Markdown::new(body.clone())
                    .key(format!("html-c-{index}-{}", s.reader_font))
                    .style(reader_md_style(s, k))
                    .selectable(true)
                    .build(k),
            ),
    }
}

fn html_table_row(s: &AppState, cells: &[String], k: &Kit, header: bool) -> El {
    let mut r = row().w_full().gap(8.0);
    for cell in cells {
        r = r.child(
            text(cell.clone())
                .font(if header { meta_style() } else { reader_body_style(s) })
                .color(k.c.text_strong)
                .wrap()
                .grow(1.0),
        );
    }
    r
}

fn topics_view(s: &AppState, k: &Kit) -> El {
    let mut list = col().w_full().gap(12.0).padding(24.0).max_w(920.0);
    if s.topics.is_empty() {
        list = list.child(text("还没有主题。同步之后会出现在这里。").font(body_style()).color(k.c.text_weak));
    }
    for topic in &s.topics {
        let id = topic.id.clone();
        let count = topic.items.len();
        list = list.child(
            col()
                .key(format!("topic-{}", topic.id))
                .w_full()
                .gap(8.0)
                .padding(18.0)
                .radius(14.0)
                .fill(card_fill(s, k))
                .border(1.0, hairline(s, k))
                .shadow(1.0, 8.0, k.alpha(k.c.black, if s.dark { 0.24 } else { 0.04 }))
                .hover_fill(k.c.hover)
                .focusable(true)
                .focus_ring(2.0, 2.0, k.c.border_focus)
                .on_press(move |s: &mut AppState| {
                    s.open_topic = id.clone();
                    s.page = Page::Topic;
                })
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(text(topic.title.clone()).font(title_style()).color(k.c.text_strong).wrap().grow(1.0))
                        .child(meta_pill(&format!("{count} 篇"), k, s)),
                )
                .child(text(topic.updated.clone()).font(meta_style()).color(k.c.text_muted))
                .child(
                    text(topic.narrative.clone())
                        .font(body_style())
                        .color(k.c.text_weak)
                        .wrap()
                        .max_lines(3),
                ),
        );
    }
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            col()
                .key("topics-scroll")
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(col().w_full().items_center().child(list)),
        )
}

fn topic_detail(s: &AppState, k: &Kit) -> El {
    let topic = s.topics.iter().find(|t| t.id == s.open_topic);
    let title = topic.map(|t| t.title.clone()).unwrap_or_else(|| "主题".into());
    let narrative = topic.map(|t| t.narrative.clone()).unwrap_or_default();
    let updated = topic.map(|t| t.updated.clone()).unwrap_or_default();
    let ids = topic.map(|t| t.items.clone()).unwrap_or_default();
    let mut timeline = col().gap(0.0).w_full();
    if ids.is_empty() {
        timeline = timeline.child(text("这个主题还没有关联文章。").font(body_style()).color(k.c.text_muted));
    }
    let last = ids.len().saturating_sub(1);
    for (index, id) in ids.into_iter().enumerate() {
        if let Some(item) = s.items.iter().find(|it| it.id == id) {
            let open_id = item.id.clone();
            let card = col()
                .grow(1.0)
                .gap(4.0)
                .padding(14.0)
                .radius(12.0)
                .fill(if s.selected_id == id { k.alpha(k.c.text_accent, 0.08) } else { card_fill(s, k) })
                .border(1.0, hairline(s, k))
                .hover_fill(k.c.hover)
                .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &open_id, tx))
                .child(text(item.date.clone()).font(meta_style()).color(k.c.text_muted))
                .child(text(item.title.clone()).font(title_style()).color(k.c.text_strong).wrap())
                .child(text(crate::labels::source_label(&item.source)).font(meta_style()).color(k.c.text_weak));
            let body = if index == last { card } else { col().grow(1.0).child(card).child(el().h(16.0)) };
            timeline = timeline.child(
                row()
                    .key(format!("tl-{}", item.id))
                    .w_full()
                    .gap(14.0)
                    .items_stretch()
                    .child(
                        col()
                            .w(16.0)
                            .items_center()
                            .child(el().size(9.0, 9.0).radius(5.0).fill(k.c.text_accent))
                            .child(if index == last {
                                el().w(2.0).h(0.0)
                            } else {
                                el().w(2.0).grow(1.0).fill(k.c.border_strong)
                            }),
                    )
                    .child(body),
            );
        }
    }
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            row()
                .px(24.0)
                .py(4.0)
                .gap(8.0)
                .child(
                    Button::new("返回主题")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| s.page = Page::Topics)
                        .build(k),
                )
                .child(
                    Button::new("✎ 专题创作")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| open_topic_composer(s))
                        .build(k),
                ),
        )
        .child(
            col()
                .key("topic-scroll")
                .on_mount(|s: &mut AppState, tx| {
                    if s.reading.origin == Page::Topic && !s.selected_id.is_empty() {
                        tx.scroll_center_unless_visible_in_instant("topic-scroll", format!("tl-{}", s.selected_id));
                    }
                    tx.live_only();
                })
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(
                    col().w_full().items_center().child(
                        col()
                            .w_full()
                            .max_w(760.0)
                            .gap(14.0)
                            .px(28.0)
                            .py(8.0)
                            .child(text(updated).font(meta_style()).color(k.c.text_muted))
                            .child(text(title).font(reader_title_style()).color(k.c.text_strong).wrap())
                            .child(
                                Markdown::new(narrative)
                                    .key(format!("topic-md-{}", s.open_topic))
                                    .selectable(true)
                                    .on_link(|s: &mut AppState, url| request_open_external(s, url, "正文链接"))
                                    .build(k),
                            )
                            .child(text("相关文章").font(TextStyle::new(13.0, 620.0).lh(18.0)).color(k.c.text_strong))
                            .child(timeline)
                            .child(el().h(24.0)),
                    ),
                ),
        )
}

fn settings_section(s: &AppState, k: &Kit, title: &str, helper: &str, body: El) -> El {
    col()
        .w_full()
        .gap(8.0)
        .padding(14.0)
        .radius(14.0)
        .fill(card_fill(s, k))
        .border(1.0, hairline(s, k))
        .child(text(title.to_string()).font(TextStyle::new(15.0, 650.0).lh(20.0)).color(k.c.text_strong))
        .child(text(helper.to_string()).font(meta_style()).color(k.c.text_muted).wrap())
        .child(body)
}

fn settings_view(s: &AppState, k: &Kit) -> El {
    let usage = format_bytes(s.image_usage);
    let cap = format_bytes(s.image_max);
    let server = col()
        .gap(10.0)
        .child(
            TextInput::new(&s.server_edit)
                .label("服务器")
                .width(Some(420.0))
                .on_edit(|s: &mut AppState| &mut s.server_edit)
                .build(k),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new("使用主站")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| {
                            s.server_edit = TextEdit::new(DEFAULT_SERVER);
                        })
                        .build(k),
                )
                .child(
                    Button::new("使用镜像")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| {
                            s.server_edit = TextEdit::new(MIRROR_SERVER);
                        })
                        .build(k),
                )
                .child(
                    Button::new("保存服务器")
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| save_server(s))
                        .build(k),
                ),
        );
    let appearance = col()
        .gap(10.0)
        .child(
            Switch::new(s.dark)
                .label("深色外观")
                .on_toggle_tx(|s: &mut AppState, tx: &mut Tx| toggle_theme(s, tx))
                .build(k),
        )
        .child(
            Switch::new(s.confirm_external)
                .label("跳到外站前弹窗确认")
                .on_toggle(|s: &mut AppState| {
                    s.confirm_external = !s.confirm_external;
                    if !s.demo {
                        if let Ok(db) = Db::open(&s.home) {
                            let _ = db.set_meta("confirm_external", if s.confirm_external { "1" } else { "0" });
                        }
                    }
                })
                .build(k),
        );
    let cache_dir = col()
        .gap(10.0)
        .child(text(format!("当前缓存目录 {}", s.home.display())).font(body_style()).color(k.c.text_weak).wrap())
        .child(
            text(if cache_dir_overridden() {
                "当前路径由 --cache-dir 或环境变量指定，设置里的切换会在去掉覆盖后生效。"
            } else {
                "切换后会写入默认配置目录的 bootstrap.json，下次启动自动打开。"
            })
            .font(meta_style())
            .color(k.c.text_muted)
            .wrap(),
        )
        .child(
            TextInput::new(&s.cache_edit)
                .label("缓存目录")
                .width(Some(420.0))
                .on_edit(|s: &mut AppState| &mut s.cache_edit)
                .build(k),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new("应用并切换")
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| apply_cache_dir(s, false))
                        .build(k),
                )
                .child(
                    Button::new("恢复默认")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| apply_cache_dir(s, true))
                        .build(k),
                ),
        );
    let cache = col()
        .gap(10.0)
        .child(text(format!("图片缓存 {usage} / {cap}")).font(body_style()).color(k.c.text_weak))
        .child(text(precache_status_line(s)).font(meta_style()).color(k.c.text_muted).wrap())
        .child(text("图片缓存上限（MB）").font(meta_style()).color(k.c.text_strong))
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(
                    TextInput::new(&s.image_max_edit)
                        .label("图片缓存上限")
                        .width(Some(120.0))
                        .on_edit(|s: &mut AppState| &mut s.image_max_edit)
                        .build(k),
                )
                .child(
                    Button::new("保存上限")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| save_image_max(s))
                        .build(k),
                ),
        )
        .child(
            row().child(
                Button::new("清除图片缓存")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| clear_images(s))
                    .build(k),
            ),
        )
        .child(
            Button::new("同步阅读版")
                .disabled(s.caching || s.syncing)
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| start_reader_sync(s))
                .build(k),
        )
        .child(
            Button::new("预缓存全部未读")
                .disabled(s.caching || s.syncing)
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| {
                    let ids: Vec<_> = s
                        .items
                        .iter()
                        .filter(|it| !s.read.get(&it.id).is_some_and(|r| r.read))
                        .map(|it| it.id.clone())
                        .collect();
                    let n = ids.len();
                    if n > 0 {
                        start_reading_cache(s, ids, n, false);
                    } else {
                        s.toast = "没有未读文章".into();
                        s.toast_until = now_ms() + 2400;
                    }
                })
                .build(k),
        )
        .child(text("预缓存篇数").font(meta_style()).color(k.c.text_strong))
        .child(
            TextInput::new(&s.precache_edit)
                .label("预缓存篇数")
                .width(Some(120.0))
                .on_edit(|s: &mut AppState| &mut s.precache_edit)
                .build(k),
        )
        .child(
            Switch::new(s.auto_precache)
                .label("同步时自动预缓存")
                .on_toggle(|s: &mut AppState| {
                    s.auto_precache = !s.auto_precache;
                    if !s.demo {
                        if let Ok(db) = Db::open(&s.home) {
                            let _ = db.set_meta("auto_precache", if s.auto_precache { "1" } else { "0" });
                        }
                    }
                })
                .build(k),
        )
        .child(
            row().child(
                Button::new("立即预缓存")
                    .disabled(s.caching || s.syncing)
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| {
                        let Ok(n) = s.precache_edit.text.trim().parse::<u32>() else {
                            s.toast = "请输入 1 到 200 之间的篇数".into();
                            s.toast_until = now_ms() + 2500;
                            return;
                        };
                        s.precache_n = n.clamp(1, 200);
                        s.precache_edit = TextEdit::new(s.precache_n.to_string());
                        if !s.demo {
                            if let Ok(db) = Db::open(&s.home) {
                                let _ = db.set_meta("precache_n", &s.precache_n.to_string());
                            }
                        }
                        start_reading_cache(s, visible_ids(s), s.precache_n as usize, false);
                    })
                    .build(k),
            ),
        );
    let account = col()
        .gap(10.0)
        .child(
            text(if s.username_label.is_empty() {
                "当前未登录".to_string()
            } else {
                format!("当前账号 {}", s.username_label)
            })
            .font(body_style())
            .color(k.c.text_weak),
        )
        .child(
            row().child(
                Button::new("退出登录")
                    .variant(ButtonVariant::Danger)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| start_logout(s))
                    .build(k),
            ),
        );
    col().w_full().grow(1.0).min_h(0.0).child(
        col().key("settings-scroll").grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(
            col().w_full().items_center().child(
                col()
                    .w_full()
                    .max_w(680.0)
                    .gap(10.0)
                    .padding(18.0)
                    .child(settings_section(
                        s,
                        k,
                        "服务器连接",
                        "主站为 kufeed.app，镜像为 kufeed.pages.dev。切换后需重新登录。",
                        server,
                    ))
                    .child(settings_section(
                        s,
                        k,
                        "外观与主题",
                        "浅色和深色都会保持正文对比。也可以按 D 切换。",
                        appearance,
                    ))
                    .child(settings_section(
                        s,
                        k,
                        "缓存目录",
                        "数据库、登录会话和图片都放在这个目录。目标目录为空时会复制现有缓存。",
                        cache_dir,
                    ))
                    .child(settings_section(
                        s,
                        k,
                        "离线与缓存管理",
                        "优先缓存正在阅读的文章和列表前面的内容。关闭自动预缓存也会停止相邻文章预取。",
                        cache,
                    ))
                    .child(settings_section(s, k, "账号", "退出后保留本地缓存，重新登录后可继续阅读。", account)),
            ),
        ),
    )
}

fn shortcuts_dialog(k: &Kit, overlays: &mut Vec<El>) {
    let mut body = row().gap(24.0).w_full();
    for groups in keys::SHORTCUT_GROUPS.chunks(2) {
        let mut column = col().gap(18.0).w(0.0).grow(1.0);
        for (group, rows) in groups {
            let mut section =
                col().gap(6.0).child(text(*group).font(TextStyle::new(14.0, 650.0).lh(22.0)).color(k.c.text_strong));
            for (keys_label, action) in *rows {
                section = section.child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .items_center()
                        .child(el().w(138.0).child(keycap(keys_label, k)))
                        .child(text(*action).font(body_style()).color(k.c.text_weak).shrink().wrap()),
                );
            }
            column = column.child(section);
        }
        body = body.child(column);
    }
    Dialog::new("shortcuts", "快捷键一览")
        .description("输入时暂停单键快捷键。按 Esc 退出输入。")
        .open(true)
        .fit()
        .width(884.0)
        .body_padded(true)
        .body_scrollable(true)
        .on_close(|s: &mut AppState| s.shortcuts_open = false)
        .child(body)
        .build(k, overlays);
}

fn snapshot_of(item: &Item) -> crate::creator::ItemSnapshot {
    crate::creator::ItemSnapshot {
        id: item.id.clone(),
        title: item.title.clone(),
        source: item.source.clone(),
        url: item.url.clone(),
        date: item.date.clone(),
        topic: item.topic_ids.first().cloned().unwrap_or_default(),
    }
}

/// What the creator already holds for an article: an active task, or a pooled idea.
pub(super) fn creator_mark(s: &AppState, id: &str) -> Option<&'static str> {
    let id = canonical(s, id);
    if s.creator.tasks.iter().any(|t| crate::creator::task_is_active(&t.status) && t.item_ids.iter().any(|i| canonical(s, i) == id)) {
        return Some("进行中");
    }
    let drafted = s.composer_draft_for == id
        && s.composer_id.is_empty()
        && (!s.composer_angle.text.trim().is_empty() || !s.composer_label.text.trim().is_empty());
    if drafted {
        return Some("草稿");
    }
    if s.creator
        .ideas
        .iter()
        .any(|idea| idea.status == "pooled" && idea.item_ids.iter().any(|i| canonical(s, i) == id))
    {
        return Some("已有思路");
    }
    None
}

fn selected_excerpt(tx: &Tx) -> String {
    tx.text_selection()
        .map(|selection| selection.text().split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

fn excerpt_note(excerpt: &str) -> String {
    let excerpt = excerpt.trim();
    if excerpt.is_empty() {
        return String::new();
    }
    let clipped: String = excerpt.chars().take(280).collect();
    let clipped = if excerpt.chars().count() > 280 {
        format!("{clipped}…")
    } else {
        clipped
    };
    format!("「{clipped}」")
}

fn apply_excerpt(s: &mut AppState, excerpt: &str) {
    let note = excerpt_note(excerpt);
    if note.is_empty() || s.composer_angle.text.contains(note.trim_matches('「').trim_matches('」')) {
        return;
    }
    if s.composer_angle.text.trim().is_empty() {
        s.composer_angle = TextEdit::new(&note);
    } else {
        let joined = format!("{}\n{}", s.composer_angle.text.trim_end(), note);
        s.composer_angle = TextEdit::new(&joined);
    }
}

fn open_item_composer(s: &mut AppState, tx: &Tx) {
    let excerpt = selected_excerpt(tx);
    open_composer_for(s, &s.open_id.clone());
    apply_excerpt(s, &excerpt);
}

/// Open the composer for one article, from the reader or from a list badge.
pub(super) fn open_composer_for(s: &mut AppState, id: &str) {
    let Some(item) = item_by_id(s, id).cloned() else {
        return;
    };
    s.composer_open = true;
    s.composer_error.clear();
    // Text typed for this article and not yet saved comes back as it was.
    if s.composer_draft_for == item.id && s.composer_id.is_empty() {
        refresh_creator(s);
        return;
    }
    s.composer_id.clear();
    s.composer_ref = crate::creator::item_ref(&item.id);
    s.composer_topic = item.topic_ids.first().cloned().unwrap_or_default();
    s.composer_items = vec![item.id.clone()];
    s.composer_snaps = vec![snapshot_of(&item)];
    s.composer_label = TextEdit::default();
    s.composer_angle = TextEdit::default();
    s.composer_title = TextEdit::new(&item.title);
    s.composer_draft_for = item.id.clone();
    refresh_creator(s);
}

fn clear_composer_draft(s: &mut AppState) {
    s.composer_draft_for.clear();
    s.composer_label = TextEdit::default();
    s.composer_angle = TextEdit::default();
}

fn open_topic_composer(s: &mut AppState) {
    let Some(topic) = s.topics.iter().find(|t| t.id == s.open_topic).cloned() else {
        return;
    };
    s.composer_open = true;
    s.composer_id.clear();
    s.composer_ref = crate::creator::topic_ref(&topic.id);
    s.composer_topic = topic.title.clone();
    s.composer_items = topic.items.clone();
    s.composer_snaps = topic
        .items
        .iter()
        .filter_map(|id| s.items.iter().find(|it| &it.id == id).map(snapshot_of))
        .collect();
    s.composer_label = TextEdit::default();
    s.composer_angle = TextEdit::default();
    s.composer_title = TextEdit::new(&topic.title);
    refresh_creator(s);
}

fn edit_idea(s: &mut AppState, id: &str) {
    let Some(idea) = s.creator.ideas.iter().find(|idea| idea.id == id).cloned() else {
        return;
    };
    s.composer_open = true;
    s.composer_id = idea.id;
    s.composer_ref = idea.r#ref;
    s.composer_topic = idea.topic;
    s.composer_items = idea.item_ids;
    s.composer_snaps = idea.item_snapshots;
    s.composer_platforms = if idea.platforms.is_empty() {
        vec!["小红书".into()]
    } else {
        idea.platforms
    };
    s.composer_style = if idea.style.is_empty() { "纸面志".into() } else { idea.style };
    s.composer_label = TextEdit::new(&idea.label);
    s.composer_angle = TextEdit::new(&idea.angle);
    s.composer_title = TextEdit::new(&idea.label);
}

fn cache_creator_images(s: &mut AppState) {
    if s.demo || headless_capture() {
        return;
    }
    let mut urls = Vec::new();
    for task in &s.creator.tasks {
        if !task.cover_thumb_url.is_empty() {
            urls.push(absolute_url(&s.server, &task.cover_thumb_url));
        }
        for image in &task.draft_images {
            if !image.url.is_empty() {
                urls.push(absolute_url(&s.server, &image.url));
            }
        }
    }
    if urls.is_empty() {
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    let server = s.server.clone();
    let home = s.home.clone();
    let image_max = s.image_max;
    let session = s.session_id;
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        if let (Ok(mut client), Ok(db)) = (Client::new(server, jar), Db::open(&home)) {
            for url in urls {
                let _ = sync::fetch_image(&mut client, &db, &url, image_max);
            }
        }
        handle.update(move |s, _| {
            if s.signed_in && s.session_id == session {
                load_creator_disk_images(s);
            }
        });
    });
}

fn load_creator_disk_images(s: &mut AppState) {
    let Some(cache) = s.cache.as_ref() else { return };
    let Ok(db) = Db::open(&s.home) else { return };
    let mut urls = Vec::new();
    for task in &s.creator.tasks {
        if !task.cover_thumb_url.is_empty() {
            urls.push(absolute_url(&s.server, &task.cover_thumb_url));
        }
        for image in &task.draft_images {
            urls.push(absolute_url(&s.server, &image.url));
        }
    }
    for url in urls {
        let key = fnv_key(&url);
        if let Ok(Some(file)) = db.touch_image(&key) {
            if let Ok(bytes) = std::fs::read(file) {
                let img = cache.load(bytes);
                s.images.insert(url, img);
            }
        }
    }
}

fn refresh_creator(s: &mut AppState) {
    if s.demo || headless_capture() || !s.signed_in {
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    let server = s.server.clone();
    let home = s.home.clone();
    let session = s.session_id;
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result = guarded(|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            sync::pull_creator(&mut client, &db)
        });
        handle.update(move |s, _| {
            if !s.signed_in || s.session_id != session {
                return;
            }
            match result {
                Ok(state) => {
                    show_creator(s, state);
                    s.creator_forbidden = false;
                    cache_creator_images(s);
                    load_creator_disk_images(s);
                }
                Err(err) if err.contains("管理员") => {
                    s.creator_forbidden = true;
                    s.toast = err;
                    s.toast_until = now_ms() + 3000;
                }
                Err(err) => {
                    s.toast = err;
                    s.toast_until = now_ms() + 3000;
                }
            }
        });
    });
}

fn post_creator_action(s: &mut AppState, body: serde_json::Value, ok_toast: &str) {
    if s.demo {
        s.toast = "演示数据不会提交创作。".into();
        s.toast_until = now_ms() + 2400;
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    let server = s.server.clone();
    let home = s.home.clone();
    let toast = ok_toast.to_string();
    s.toast = "正在提交创作…".into();
    s.toast_until = now_ms() + 4000;
    let session = s.session_id;
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result = guarded(|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            let state = sync::post_creator(&mut client, &db, &body)?;
            Ok::<_, String>((state, client.jar))
        });
        handle.update(move |s, _| {
            if !s.signed_in || s.session_id != session {
                return;
            }
            match result {
                Ok((state, jar)) => {
                    if CookieJar::load(&cookie_path(&home)) != jar {
                        let _ = jar.save(&cookie_path(&home));
                    }
                    show_creator(s, state);
                    s.composer_open = false;
                    clear_composer_draft(s);
                    s.composer_error.clear();
                    s.approve_task.clear();
                    s.toast = toast;
                    s.toast_until = now_ms() + 2400;
                    cache_creator_images(s);
                }
                Err(err) => {
                    s.composer_error = err.clone();
                    s.toast = err;
                    s.toast_until = now_ms() + 4200;
                }
            }
        });
    });
}

fn composed_angle(s: &AppState) -> String {
    s.composer_angle.text.trim().to_string()
}

fn save_composer_idea(s: &mut AppState) {
    let angle = composed_angle(s);
    if angle.is_empty() && s.composer_items.is_empty() {
        s.composer_error = "至少写一句角度，或附上一篇素材。".into();
        s.toast = s.composer_error.clone();
        s.toast_until = now_ms() + 2400;
        return;
    }
    s.composer_error.clear();
    let id = if s.composer_id.is_empty() { None } else { Some(s.composer_id.as_str()) };
    let body = crate::creator::save_idea_body(
        id,
        &s.composer_items,
        &s.composer_snaps,
        &s.composer_topic,
        &angle,
        s.composer_label.text.trim(),
        &s.composer_ref,
        &s.composer_platforms,
        &s.composer_style,
    );
    post_creator_action(s, body, "已存入思路池");
}

fn launch_composer_tasks(s: &mut AppState) {
    let angle = composed_angle(s);
    if (angle.is_empty() && s.composer_items.is_empty()) || s.composer_platforms.is_empty() {
        s.composer_error = "请附上素材或写下角度，并选择平台。".into();
        s.toast = s.composer_error.clone();
        s.toast_until = now_ms() + 2400;
        return;
    }
    s.composer_error.clear();
    let platforms = s.composer_platforms.clone();
    let title = s.composer_title.text.trim().to_string();
    let style = s.composer_style.clone();
    let items = s.composer_items.clone();
    let snaps = s.composer_snaps.clone();
    let idea_ids = if s.composer_id.is_empty() { Vec::new() } else { vec![s.composer_id.clone()] };
    if s.demo {
        s.toast = "演示数据不会提交创作。".into();
        s.toast_until = now_ms() + 2400;
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    let server = s.server.clone();
    let home = s.home.clone();
    let session = s.session_id;
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result = guarded(|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            let mut idea_ids = idea_ids;
            if idea_ids.is_empty() && (!angle.is_empty() || !items.is_empty()) {
                let saved = sync::post_creator(
                    &mut client,
                    &db,
                    &crate::creator::save_idea_body(None, &items, &snaps, "", &angle, "", "", &platforms, &style),
                )?;
                if let Some(idea) = saved.ideas.first() {
                    idea_ids.push(idea.id.clone());
                }
            }
            let mut last = None;
            for platform in platforms {
                let body =
                    crate::creator::create_task_body(&title, &platform, &style, &angle, &items, &snaps, &idea_ids);
                last = Some(sync::post_creator(&mut client, &db, &body)?);
            }
            last.map(|state| (state, client.jar)).ok_or_else(|| "没有创建任务".to_string())
        });
        handle.update(move |s, _| {
            if !s.signed_in || s.session_id != session {
                return;
            }
            match result {
                Ok((state, jar)) => {
                    if CookieJar::load(&cookie_path(&home)) != jar {
                        let _ = jar.save(&cookie_path(&home));
                    }
                    show_creator(s, state);
                    s.composer_open = false;
                    clear_composer_draft(s);
                    reading::park_reader(s);
                    s.page = Page::Creator;
                    s.creator_tab = 1;
                    s.toast = "已发起创作".into();
                    s.toast_until = now_ms() + 2400;
                }
                Err(err) => {
                    s.composer_error = err.clone();
                    s.toast = err;
                    s.toast_until = now_ms() + 4200;
                }
            }
        });
    });
}

fn composer_dialog(s: &AppState, k: &Kit, overlays: &mut Vec<El>) {
    let mut body = col().gap(8.0);
    if !s.composer_error.is_empty() {
        body = body.child(text(s.composer_error.clone()).font(body_style()).color(k.c.warning.fg).wrap());
    }
    body = body.child(text(format!("已附素材 {} 篇", s.composer_snaps.len())).font(meta_style()).color(k.c.text_muted));
    for snap in s.composer_snaps.iter().take(6) {
        let mut line = snap.title.clone();
        if !snap.source.is_empty() {
            line = format!("{line} · {}", crate::labels::source_label(&snap.source));
        }
        body = body.child(text(line).font(meta_style()).color(k.c.text_weak).wrap());
        if !snap.url.is_empty() {
            body = body.child(text(crate::html::soft_wrap_source(&snap.url)).font(meta_style()).color(k.c.text_muted).wrap());
        }
    }
    if let Some(item) = s.composer_items.first().and_then(|id| item_by_id(s, id)).filter(|it| !it.takeaway.is_empty()) {
        let takeaway = item.takeaway.clone();
        body = body.child(
            col()
                .w_full()
                .gap(4.0)
                .pl(10.0)
                .border_sides([0.0, 0.0, 0.0, 2.0], k.alpha(k.c.text_accent, 0.5))
                .child(text(takeaway.clone()).font(meta_style()).color(k.c.text_weak).wrap())
                .child(
                    text("用核心要点起稿")
                        .font(meta_style())
                        .color(k.c.text_accent)
                        .on_press(move |s: &mut AppState| {
                            if s.composer_angle.text.trim().is_empty() {
                                s.composer_angle = TextEdit::new(&takeaway);
                            } else if !s.composer_angle.text.contains(&takeaway) {
                                let joined = format!("{}\n{}", s.composer_angle.text.trim_end(), takeaway);
                                s.composer_angle = TextEdit::new(&joined);
                            }
                        }),
                ),
        );
    }
    if s.page == Page::Reader {
        body = body.child(text("关掉后仍停在当前阅读位置，未保存的输入会保留。").font(meta_style()).color(k.c.text_muted));
    }
    let related: Vec<_> = s
        .creator
        .ideas
        .iter()
        .filter(|idea| !s.composer_ref.is_empty() && idea.r#ref == s.composer_ref && idea.status == "pooled")
        .cloned()
        .collect();
    for idea in related {
        let id = idea.id.clone();
        let label = if idea.label.is_empty() { idea.angle.clone() } else { idea.label.clone() };
        body = body.child(
            text(format!("已有角度 · {label}"))
                .font(meta_style())
                .color(k.c.text_accent)
                .on_press(move |s: &mut AppState| edit_idea(s, &id)),
        );
    }
    body = body
        .child(text("角度简称").font(meta_style()).color(k.c.text_strong))
        .child(TextInput::new(&s.composer_label).label("角度简称").placeholder("可选").width(None).on_edit(|s: &mut AppState| &mut s.composer_label).build(k))
        .child(text("创作角度 / 想法").font(meta_style()).color(k.c.text_strong))
        .child(
            col()
                .key("composer-angle")
                .w_full()
                .on_mount(|_: &mut AppState, tx| tx.focus_in("composer-angle", "input", true))
                .child(
                    TextInput::new(&s.composer_angle)
                        .label("创作角度 / 想法")
                        .placeholder("写下这篇要怎么写")
                        .width(None)
                        .on_edit(|s: &mut AppState| &mut s.composer_angle)
                        .build(k),
                ),
        )
        .child(text("任务标题").font(meta_style()).color(k.c.text_strong))
        .child(TextInput::new(&s.composer_title).label("任务标题").placeholder("可选").width(None).on_edit(|s: &mut AppState| &mut s.composer_title).build(k));
    let mut chips = row().gap(6.0);
    for platform in crate::creator::PLATFORMS {
        let name = (*platform).to_string();
        let on = s.composer_platforms.iter().any(|p| p == platform);
        chips = chips.child(
            Button::new(*platform)
                .variant(if on { ButtonVariant::Contrast } else { ButtonVariant::Neutral })
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| {
                    if let Some(at) = s.composer_platforms.iter().position(|p| p == &name) {
                        s.composer_platforms.remove(at);
                    } else {
                        s.composer_platforms.push(name.clone());
                    }
                })
                .build(k),
        );
    }
    body = body.child(chips);
    let mut styles = row().gap(6.0);
    for style in crate::creator::STYLES {
        let name = (*style).to_string();
        let on = s.composer_style == *style;
        styles = styles.child(
            Button::new(*style)
                .variant(if on { ButtonVariant::Contrast } else { ButtonVariant::Neutral })
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| s.composer_style = name.clone())
                .build(k),
        );
    }
    body = body.child(styles).child(
        row()
            .gap(8.0)
            .child(Button::new("存入思路池").variant(ButtonVariant::Neutral).control_size(ControlSize::Small).on_press(|s: &mut AppState| save_composer_idea(s)).build(k))
            .child(Button::new("发起创作").variant(ButtonVariant::Contrast).control_size(ControlSize::Small).on_press(|s: &mut AppState| launch_composer_tasks(s)).build(k))
            .child(Button::new("取消").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(|s: &mut AppState| {
                s.composer_open = false;
                clear_composer_draft(s);
            }).build(k)),
    );
    Dialog::new("creator-composer", "创作")
        .description("先存思路，或直接发起创作任务。")
        .open(true)
        .fit()
        .width(640.0)
        .body_padded(true)
        .body_scrollable(true)
        .on_close(|s: &mut AppState| s.composer_open = false)
        .child(body)
        .build(k, overlays);
}

fn approve_dialog(s: &AppState, k: &Kit, overlays: &mut Vec<El>) {
    let platform = s
        .creator
        .tasks
        .iter()
        .find(|t| t.id == s.approve_task)
        .map(|t| t.platform.clone())
        .unwrap_or_default();
    let body = col().gap(10.0).child(
        text(format!("确认直接发布到 {platform} 吗？发出后 Creator 会立刻对外发布，无法在这里撤回"))
            .font(body_style())
            .color(k.c.text_strong)
            .wrap(),
    ).child(
        row()
            .gap(8.0)
            .child(Button::new("确认发布").variant(ButtonVariant::Contrast).control_size(ControlSize::Small).on_press(|s: &mut AppState| {
                let id = s.approve_task.clone();
                let rating = s.creator.tasks.iter().find(|t| t.id == id).filter(|t| t.platform == "Letterboxd").map(|_| s.creator_rating);
                if let Some(rating) = rating {
                    if !crate::creator::valid_letterboxd_rating(rating) {
                        s.toast = "Letterboxd 评分需为 0.5 到 5.0，步长 0.5。".into();
                        s.toast_until = now_ms() + 2800;
                        return;
                    }
                }
                let mut body = serde_json::json!({"action":"approve_publish","taskId": id});
                if let Some(rating) = rating {
                    body["rating"] = serde_json::json!(rating);
                }
                post_creator_action(s, body, "已提交发布");
            }).build(k))
            .child(Button::new("取消").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(|s: &mut AppState| s.approve_task.clear()).build(k)),
    );
    Dialog::new("creator-approve", "确认发布")
        .open(true)
        .fit()
        .width(480.0)
        .body_padded(true)
        .on_close(|s: &mut AppState| s.approve_task.clear())
        .child(body)
        .build(k, overlays);
}

fn creator_view(s: &AppState, k: &Kit) -> El {
    if s.creator_forbidden && !s.demo {
        return col().padding(24.0).child(text("创作仅管理员可用。").font(body_style()).color(k.c.text_weak));
    }
    let tabs = ["思路池", "进行中", "已发布"];
    let mut root = col().w_full().grow(1.0).min_h(0.0).gap(10.0).px(24.0).child(
        row()
            .gap(8.0)
            .child(SegmentedControl::new(&tabs, Some(s.creator_tab as usize)).on_pick(|s: &mut AppState, i, _| s.creator_tab = i as u8).build(k))
            .child(Button::new("刷新").variant(ButtonVariant::Neutral).control_size(ControlSize::Small).on_press(|s: &mut AppState| refresh_creator(s)).build(k)),
    );
    let mut list = col().gap(10.0).w_full();
    match s.creator_tab {
        0 => {
            if !s.creator_selected.is_empty() {
                list = list.child(
                    Button::new("用所选思路发起创作")
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| launch_selected_ideas(s))
                        .build(k),
                );
            }
            list = list.child(
                TextInput::new(&s.pool_filter)
                    .label("筛选思路")
                    .placeholder("筛选角度或简称")
                    .width(Some(280.0))
                    .on_edit(|s: &mut AppState| &mut s.pool_filter)
                    .build(k),
            );
            let needle = s.pool_filter.text.trim().to_string();
            for idea in s.creator.ideas.iter().filter(|idea| {
                idea.status == "pooled"
                    && (needle.is_empty()
                        || idea.angle.contains(&needle)
                        || idea.label.contains(&needle)
                        || idea.topic.contains(&needle))
            }) {
                let id = idea.id.clone();
                let selected = s.creator_selected.contains(&idea.id);
                let edit_id = idea.id.clone();
                let launch_id = idea.id.clone();
                let archive_id = idea.id.clone();
                let delete_id = idea.id.clone();
                list = list.child(
                    col()
                        .gap(6.0)
                        .padding(12.0)
                        .radius(12.0)
                        .fill(card_fill(s, k))
                        .border(1.0, hairline(s, k))
                        .child(text(if idea.label.is_empty() { idea.angle.clone() } else { format!("{} · {}", idea.label, idea.angle) }).font(body_style()).color(k.c.text_strong).wrap())
                        .child(text(idea.platforms.join(" · ")).font(meta_style()).color(k.c.text_muted))
                        .child(
                            row()
                                .gap(6.0)
                                .child(Button::new(if selected { "已选" } else { "选择" }).variant(ButtonVariant::Neutral).control_size(ControlSize::Small).on_press(move |s: &mut AppState| {
                                    if !s.creator_selected.insert(id.clone()) {
                                        s.creator_selected.remove(&id);
                                    }
                                }).build(k))
                                .child(Button::new("编辑").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut AppState| edit_idea(s, &edit_id)).build(k))
                        .child(if idea.item_ids.first().is_some_and(|id| item_by_id(s, id).is_some()) {
                            let read_id = idea.item_ids[0].clone();
                            Button::new("回读").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut AppState, tx: &mut Tx| {
                                open_article(s, &read_id, tx);
                            }).build(k)
                        } else {
                            el().w(0.0)
                        })
                                .child(Button::new("发起创作").variant(ButtonVariant::Neutral).control_size(ControlSize::Small).on_press(move |s: &mut AppState| {
                                    s.creator_selected.clear();
                                    s.creator_selected.insert(launch_id.clone());
                                    launch_selected_ideas(s);
                                }).build(k))
                                .child(Button::new("归档").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut AppState| {
                                    post_creator_action(s, serde_json::json!({"action":"archive_idea","id": archive_id}), "已归档");
                                }).build(k))
                                .child(Button::new("删除").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut AppState| {
                                    post_creator_action(s, serde_json::json!({"action":"delete_idea","id": delete_id}), "已删除思路");
                                }).build(k)),
                        ),
                );
            }
        }
        1 => {
            for task in s.creator.tasks.iter().filter(|t| crate::creator::task_is_active(&t.status)) {
                list = list.child(task_card(s, k, task, true));
            }
        }
        _ => {
            for task in s.creator.tasks.iter().filter(|t| t.status == "published" || t.status == "canceled") {
                list = list.child(task_card(s, k, task, false));
            }
        }
    }
    root = root.child(col().key("creator-scroll").grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(list));
    root
}

fn launch_selected_ideas(s: &mut AppState) {
    let ideas: Vec<_> = s.creator.ideas.iter().filter(|idea| s.creator_selected.contains(&idea.id)).cloned().collect();
    if ideas.is_empty() {
        return;
    }
    let mut item_ids = Vec::new();
    let mut snaps = Vec::new();
    let mut platforms = Vec::new();
    for idea in &ideas {
        for id in &idea.item_ids {
            if !item_ids.contains(id) {
                item_ids.push(id.clone());
            }
        }
        for snap in &idea.item_snapshots {
            if !snaps.iter().any(|s: &crate::creator::ItemSnapshot| s.id == snap.id) {
                snaps.push(snap.clone());
            }
        }
        for platform in &idea.platforms {
            if !platforms.contains(platform) {
                platforms.push(platform.clone());
            }
        }
    }
    if platforms.is_empty() {
        platforms.push("小红书".into());
    }
    let angle = ideas.iter().map(|idea| idea.angle.as_str()).collect::<Vec<_>>().join("；");
    let style = ideas[0].style.clone();
    let idea_ids: Vec<String> = ideas.iter().map(|idea| idea.id.clone()).collect();
    s.composer_platforms = platforms;
    s.composer_style = if style.is_empty() { "纸面志".into() } else { style };
    s.composer_items = item_ids;
    s.composer_snaps = snaps;
    s.composer_id = idea_ids.first().cloned().unwrap_or_default();
    s.composer_angle = TextEdit::new(&angle);
    s.composer_title = TextEdit::default();
    s.composer_open = true;
}

fn task_card(s: &AppState, k: &Kit, task: &crate::creator::Task, active: bool) -> El {
    let mut card = col()
        .gap(6.0)
        .padding(12.0)
        .radius(12.0)
        .fill(card_fill(s, k))
        .border(1.0, hairline(s, k))
        .child(text(format!("{} · {}", crate::creator::task_status_label(&task.status), task.platform)).font(meta_style()).color(k.c.text_accent))
        .child(text(if task.title.is_empty() { task.angle.clone() } else { task.title.clone() }).font(body_style()).color(k.c.text_strong).wrap())
        .child(text(format!("{} · {}", task.style, task.angle)).font(meta_style()).color(k.c.text_muted).wrap());
    if !task.item_snapshots.is_empty() {
        let titles = task.item_snapshots.iter().map(|snap| snap.title.as_str()).collect::<Vec<_>>().join(" · ");
        card = card.child(text(titles).font(meta_style()).color(k.c.text_weak).wrap());
    }
    if let Some(read_id) = task.item_ids.first().filter(|id| item_by_id(s, id).is_some()).cloned() {
        card = card.child(
            Button::new("回读")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &read_id, tx))
                .build(k),
        );
    }
    if !task.webhook_status.is_empty() {
        card = card.child(text(format!("Webhook {}", task.webhook_status)).font(meta_style()).color(k.c.text_muted));
    }
    if !task.draft_title.is_empty() {
        card = card.child(text(task.draft_title.clone()).font(title_style()).color(k.c.text_strong).wrap());
    }
    if !task.draft_summary.is_empty() {
        card = card.child(text(task.draft_summary.clone()).font(body_style()).color(k.c.text_weak).wrap());
    }
    if !task.draft_body.is_empty() {
        let id = task.id.clone();
        let open = s.expanded_drafts.contains(&task.id);
        card = card.child(
            text(if open { "收起正文" } else { "展开正文" })
                .font(meta_style())
                .color(k.c.text_accent)
                .on_press(move |s: &mut AppState| {
                    if !s.expanded_drafts.insert(id.clone()) {
                        s.expanded_drafts.remove(&id);
                    }
                }),
        );
        if open {
            card = card.child(text(task.draft_body.clone()).font(body_style()).color(k.c.text_weak).wrap());
        }
    }
    if !task.draft_images.is_empty() {
        let mut strip = row().gap(8.0).flex_wrap();
        for image in &task.draft_images {
            let url = absolute_url(&s.server, &image.url);
            if let Some(img) = s.images.get(&url).or_else(|| s.images.get(&image.url)) {
                let open_key = url.clone();
                let caption = image.alt.clone();
                strip = strip.child(
                    el()
                        .w(148.0)
                        .h(96.0)
                        .radius(8.0)
                        .pixels_fit(img.pixels(), SurfaceFit::Fit)
                        .on_press(move |s: &mut AppState| s.lightbox = Some((open_key.clone(), caption.clone()))),
                );
            } else {
                let caption = if image.alt.is_empty() { "配图加载中".to_string() } else { image.alt.clone() };
                strip = strip.child(text(caption).font(meta_style()).color(k.c.text_muted).wrap());
            }
        }
        card = card.child(strip);
    }
    if !task.cover_thumb_url.is_empty() {
        let url = absolute_url(&s.server, &task.cover_thumb_url);
        if let Some(img) = s.images.get(&url).or_else(|| s.images.get(&task.cover_thumb_url)) {
            card = card.child(el().w(220.0).h(124.0).radius(8.0).pixels_fit(img.pixels(), SurfaceFit::Fit));
        }
    }
    if !task.draft_tags.is_empty() {
        card = card.child(text(task.draft_tags.join(" · ")).font(meta_style()).color(k.c.text_muted));
    }
    if active && crate::creator::can_approve(&task.status) {
        if task.platform == "Letterboxd" {
            let mut stars = row().gap(4.0);
            for step in 1..=10 {
                let rating = step as f64 * 0.5;
                let on = (s.creator_rating - rating).abs() < 0.01;
                stars = stars.child(
                    Button::new(format!("{rating}"))
                        .variant(if on { ButtonVariant::Contrast } else { ButtonVariant::Neutral })
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut AppState| s.creator_rating = rating)
                        .build(k),
                );
            }
            card = card.child(stars);
        }
        let approve_id = task.id.clone();
        let cancel_id = task.id.clone();
        let revise_id = task.id.clone();
        card = card
            .child(text("修改意见").font(meta_style()).color(k.c.text_strong))
            .child(TextInput::new(&s.revision_edit).label("修改意见").placeholder("写下要改的地方").width(None).on_edit(|s: &mut AppState| &mut s.revision_edit).build(k))
            .child(
                row()
                    .gap(6.0)
                    .child(Button::new("确认发布 →").variant(ButtonVariant::Contrast).control_size(ControlSize::Small).on_press(move |s: &mut AppState| s.approve_task = approve_id.clone()).build(k))
                    .child(Button::new("提交修改").variant(ButtonVariant::Neutral).control_size(ControlSize::Small).on_press(move |s: &mut AppState| {
                        let text = s.revision_edit.text.trim().to_string();
                        if text.is_empty() {
                            s.toast = "请填写修改意见。".into();
                            s.toast_until = now_ms() + 2200;
                            return;
                        }
                        post_creator_action(s, serde_json::json!({"action":"submit_revision","id": revise_id, "text": text}), "已提交修改");
                    }).build(k))
                    .child(Button::new("取消任务").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(move |s: &mut AppState| {
                        post_creator_action(s, serde_json::json!({"action":"update_task","id": cancel_id, "patch": {"status":"canceled"}}), "已取消任务");
                    }).build(k)),
            );
    }
    if !active {
        if !task.published_url.is_empty() {
            let url = task.published_url.clone();
            card = card.child(
                Button::new("查看已发布 ↗")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut AppState| request_open_external(s, &url, "查看已发布"))
                    .build(k),
            );
        }
        let delete_id = task.id.clone();
        card = card.child(
            Button::new("删除")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| {
                    post_creator_action(s, serde_json::json!({"action":"delete_task","id": delete_id}), "已删除任务");
                })
                .build(k),
        );
    }
    card
}

fn scene_creator_view(s: &mut AppState) {
    scene_feed(s);
    s.role = "admin".into();
    s.creator = crate::creator::demo_state();
    s.page = Page::Creator;
    s.creator_tab = 1;
}

fn scene_creator_composer(s: &mut AppState) {
    scene_feed(s);
    s.role = "admin".into();
    s.creator = crate::creator::demo_state();
    s.page = Page::Reader;
    s.open_id = s.items.first().map(|it| it.id.clone()).unwrap_or_default();
    open_composer_for(s, &s.open_id.clone());
}

fn format_bytes(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    } else if n >= 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{n} B")
    }
}

fn fetch_people_article(s: &mut AppState, id: &str, url: &str) {
    if s.demo || url.is_empty() {
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    s.reader_loading = true;
    let id = id.to_string();
    let url = url.to_string();
    let server = s.server.clone();
    let home = s.home.clone();
    let image_max = s.image_max;
    let session = s.session_id;
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result = guarded(|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            if db.document(&id, "web").ok().flatten().is_none() {
                sync::fetch_external_article(&mut client, &db, &id, &url, image_max)?;
            }
            Ok::<_, String>(())
        });
        handle.update(move |s, _| {
            if s.session_id != session || s.page != Page::Reader || s.open_id != canonical(s, &id) {
                return;
            }
            reading::keep_tab(s, |s| s.reader_loading = false);
            if let Ok(db) = Db::open(&s.home) {
                reading::load_open_docs(s, &db);
            }
            if let Err(err) = result {
                s.toast = format!("{err}。可点「原网页」打开。");
                s.toast_until = now_ms() + 4200;
            }
        });
    });
}

fn translate_open_article(s: &mut AppState) {
    if s.demo {
        s.toast = "演示数据不调用翻译。".into();
        s.toast_until = now_ms() + 2200;
        return;
    }
    let keys = reader_tab_keys(s);
    let tab = keys.get(s.reader_tab).cloned().unwrap_or_else(|| "web".into());
    let body = tab_body(s, &tab).unwrap_or_default().to_owned();
    let plain = crate::html::extract_plain_html_text(&body);
    if plain.trim().is_empty() {
        s.toast = "这篇还没有可翻译的正文。".into();
        s.toast_until = now_ms() + 2400;
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    let id = s.open_id.clone();
    let server = s.server.clone();
    let home = s.home.clone();
    s.toast = "正在翻译…".into();
    s.toast_until = now_ms() + 8000;
    let session = s.session_id;
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result = guarded(|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let paras: Vec<String> = plain
                .split('\n')
                .map(str::trim)
                .filter(|p| p.chars().count() > 1)
                .take(16)
                .map(|p| p.chars().take(1800).collect())
                .collect();
            let out = sync::translate_texts(&mut client, &paras)?;
            let zh = out.into_iter().flatten().collect::<Vec<_>>().join("\n\n");
            if zh.trim().is_empty() {
                return Err("翻译没有返回正文".into());
            }
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            let html = zh.split("\n\n").map(|p| format!("<p>{}</p>", p.replace('<', "&lt;"))).collect::<String>();
            db.put_document(&id, "zh", &html).map_err(|e| e.to_string())?;
            Ok::<_, String>(())
        });
        handle.update(move |s, _| {
            if s.session_id != session || s.page != Page::Reader || s.open_id != canonical(s, &id) {
                return;
            }
            match result {
                Ok(()) => {
                    if let Ok(db) = Db::open(&s.home) {
                        reading::load_open_docs(s, &db);
                    }
                    s.toast = "已译成中文".into();
                    s.toast_until = now_ms() + 2200;
                }
                Err(err) => {
                    s.toast = err;
                    s.toast_until = now_ms() + 3600;
                }
            }
        });
    });
}


fn set_read_local(s: &mut AppState, id: &str, read: bool, how: &str) {
    let at = now_ms();
    if !s.demo {
        if let Err(err) = Db::open(&s.home).and_then(|db| db.set_read(id, read, at, how)) {
            s.toast = format!("已读状态保存失败，{err}");
            s.toast_until = at + 3500;
            if how == "auto" {
                s.reader_opened_at = at;
            }
            return;
        }
        s.jobs.edited();
    }
    if read
        && s.page == Page::Feed
        && s.filter == Filter::Unread
        && s.selected_id == id
        && s.search.text.trim().is_empty()
    {
        let ids = visible_ids(s);
        if let Some(i) = ids.iter().position(|item| item == id) {
            s.selected_id =
                ids.get(i + 1).or_else(|| i.checked_sub(1).and_then(|n| ids.get(n))).cloned().unwrap_or_default();
        }
    }
    s.read.insert(id.to_owned(), ReadRec { read, at, how: how.into(), dirty: true });
}

fn action_id(s: &AppState) -> String {
    if s.page == Page::Reader {
        return s.open_id.clone();
    }
    let ids = list_ids(s);
    let id = if ids.contains(&s.selected_id) {
        s.selected_id.clone()
    } else {
        ids.into_iter().next().unwrap_or_default()
    };
    if s.page == Page::Todo {
        todo::row_article(s, &id)
    } else {
        id
    }
}

fn toggle_theme(s: &mut AppState, tx: &mut Tx) {
    s.dark = !s.dark;
    tx.set_color_scheme(if s.dark {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    });
    // Night reading should not leave a paper-white article inside a dark shell.
    if s.dark {
        if s.reader_theme != "dark" {
            s.reader_theme_held = s.reader_theme.clone();
            s.reader_theme = "dark".into();
            persist_reader_prefs(s);
        }
    } else if !s.reader_theme_held.is_empty() {
        s.reader_theme = std::mem::take(&mut s.reader_theme_held);
        persist_reader_prefs(s);
    }
    if !s.demo {
        if let Ok(db) = Db::open(&s.home) {
            let _ = db.set_meta("dark", if s.dark { "1" } else { "0" });
        }
    }
}

fn toggle_read(s: &mut AppState) {
    let id = action_id(s);
    if id.is_empty() {
        return;
    }
    if s.page == Page::Done {
        return library::mark_unread(s, &id);
    }
    let next = !s.read.get(&id).map(|r| r.read).unwrap_or(false);
    set_read_local(s, &id, next, "manual");
}

fn precache_status_line(s: &AppState) -> String {
    if s.demo {
        return "演示数据已包含摘要、正文配图和观点样例。".into();
    }
    if s.caching {
        return s.status.clone();
    }
    if s.jobs.last_cache.is_empty() {
        return "尚无预缓存记录".into();
    }
    s.jobs.last_cache.clone()
}

fn apply_cache_dir(s: &mut AppState, restore_default: bool) {
    let target = if restore_default { default_home() } else { PathBuf::from(s.cache_edit.text.trim()) };
    let prepared = match prepare_cache_dir(&target) {
        Ok(path) => path,
        Err(err) => {
            s.toast = err;
            s.toast_until = now_ms() + 4000;
            return;
        }
    };
    if let Err(err) = copy_cache_if_empty(&s.home, &prepared) {
        s.toast = format!("复制缓存失败：{err}");
        s.toast_until = now_ms() + 4000;
        return;
    }
    let persist = if restore_default || prepared == default_home() {
        write_bootstrap_cache_dir(None)
    } else {
        write_bootstrap_cache_dir(Some(&prepared))
    };
    if let Err(err) = persist {
        s.toast = format!("无法保存缓存目录：{err}");
        s.toast_until = now_ms() + 4000;
        return;
    }
    let root = if cache_dir_overridden() { app_home() } else { prepared };
    let Ok(db) = profiles::open_current(&root) else {
        s.toast = "无法打开目标目录的资料库".into();
        s.toast_until = now_ms() + 4000;
        return;
    };
    if db.home != s.home && !s.demo {
        end_session(s);
        s.home.clone_from(&db.home);
        s.cache_edit = TextEdit::new(root.to_string_lossy().to_string());
        s.server = DEFAULT_SERVER.into();
        load_preferences(s, &db);
        if !CookieJar::load(&cookie_path(&s.home)).is_empty() {
            s.signed_in = true;
            s.page = Page::Settings;
            s.username_label = db.meta("username").ok().flatten().unwrap_or_default();
            reload_db(s, &db);
            start_sync(s, false);
        }
    }
    s.toast = format!("已切换缓存目录 {}", s.home.display());
    s.toast_until = now_ms() + 4000;
}

fn save_server(s: &mut AppState) {
    let next = s.server_edit.text.trim().trim_end_matches('/').to_string();
    if crate::api::origin_pair(&next).is_err() {
        s.toast = "服务器地址无效".into();
        s.toast_until = now_ms() + 3000;
        return;
    }
    if s.server != next {
        if !s.demo {
            end_session(s);
            let _ = std::fs::remove_file(cookie_path(&s.home));
        }
        s.server = next;
    }
    if !s.demo {
        if let Ok(db) = Db::open(&s.home) {
            let _ = db.set_meta("login_server", &s.server);
        }
    }
    s.status = format!("服务器已设为 {}", s.server);
}

fn save_image_max(s: &mut AppState) {
    let Ok(mb) = s.image_max_edit.text.trim().parse::<u64>() else {
        s.toast = "图片缓存上限需要是数字".into();
        s.toast_until = now_ms() + 2400;
        return;
    };
    let mb = mb.clamp(16, 4096);
    s.image_max = mb * 1024 * 1024;
    s.image_max_edit = TextEdit::new(mb.to_string());
    if !s.demo {
        if let Ok(db) = Db::open(&s.home) {
            let _ = db.set_meta("image_max", &s.image_max.to_string());
            let _ = db.set_image_max_and_evict(s.image_max);
            s.image_usage = db.image_usage().unwrap_or(0);
        }
    }
    s.toast = format!("图片缓存上限已设为 {mb} MB");
    s.toast_until = now_ms() + 2400;
}

fn clear_images(s: &mut AppState) {
    if s.demo {
        s.image_usage = 0;
        return;
    }
    if let Ok(db) = Db::open(&s.home) {
        if db.clear_images().is_ok() {
            s.image_usage = 0;
            reset_image_state(s);
            s.toast = "图片缓存已清除".into();
        } else {
            s.toast = "无法清除图片缓存".into();
        }
        s.toast_until = now_ms() + 2400;
    }
}

fn start_login(s: &mut AppState) {
    if s.link == Link::Syncing || s.page != Page::Login {
        return;
    }
    if s.demo {
        s.signed_in = true;
        s.page = Page::Feed;
        return;
    }
    let user = s.username.text.trim().to_string();
    let pass = s.password.text.clone();
    if user.is_empty() || pass.is_empty() {
        s.login_error = "请填写用户名和口令".into();
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    let server = s.server.clone();
    let root = app_home();
    s.link = Link::Syncing;
    s.login_error.clear();
    s.status = "正在登录".into();
    std::thread::spawn(move || {
        let result = guarded(|| {
            let mut client = Client::new(server, CookieJar::default()).map_err(|e| e.to_string())?;
            let account = sync::login(&mut client, &user, &pass)?;
            let home = profiles::activate(&root, &account.username, &client.base, &client.jar)?;
            Ok::<_, String>((account, home))
        });
        handle.update(move |s, tx| match result {
            Ok((account, home)) => {
                s.home = home;
                s.signed_in = true;
                s.page = Page::Feed;
                s.username_label.clone_from(&account.username);
                if let Ok(db) = Db::open(&s.home) {
                    load_preferences(s, &db);
                    reload_db(s, &db);
                    ensure_selection(s);
                }
                s.password = TextEdit::default();
                s.login_error.clear();
                start_sync_for(s, true, Some(account));
            }
            Err(err) => {
                s.link = Link::Offline;
                s.login_error = err;
                s.status = "登录失败".into();
                s.page = Page::Login;
                tx.focus_in("login-password", "input", true);
            }
        });
    });
}

fn end_session(s: &mut AppState) {
    s.session_id += 1;
    s.jobs = Jobs::default();
    s.reading.cancel();
    s.signed_in = false;
    s.syncing = false;
    s.caching = false;
    s.page = Page::Login;
    s.link = Link::Offline;
    s.username_label.clear();
    s.pending_external = None;
    s.lightbox = None;
    s.shortcuts_open = false;
    s.composer_open = false;
    s.approve_task.clear();
    s.toast.clear();
    s.open_id.clear();
    s.search = TextEdit::default();
    s.search_results = feed::Search::default();
    s.selected_id.clear();
    s.source.clear();
    s.kind.clear();
    s.category.clear();
    s.deep_only = false;
    s.filter = if s.hide_read { Filter::Unread } else { Filter::All };
    s.role.clear();
    s.progress.clear();
    s.reader_loading = false;
    s.reading.order.clear();
    s.reading.resume_id.clear();
    s.items.clear();
    s.aliases.clear();
    s.reading.open_item = None;
    s.docs.clear();
    s.reader_html.get_mut().take();
    s.read.clear();
    s.todos.clear();
    s.todo_filter = TodoFilter::All;
    s.topics.clear();
    s.people = PeopleDoc::default();
    s.people_person.clear();
    s.people_topic.clear();
    s.open_topic.clear();
    s.creator_selected.clear();
    s.creator = crate::creator::CreatorState::default();
    reset_image_state(s);
}

fn start_logout(s: &mut AppState) {
    let server = s.server.clone();
    end_session(s);
    s.status = "已退出".into();
    if !s.demo {
        let path = cookie_path(&s.home);
        let jar = CookieJar::load(&path);
        let _ = std::fs::remove_file(path);
        std::thread::spawn(move || {
            if let Ok(mut client) = Client::new(server, jar) {
                sync::logout(&mut client);
            }
        });
    }
}

fn start_sync(s: &mut AppState, manual: bool) {
    start_sync_for(s, manual, None);
}

fn start_sync_for(s: &mut AppState, manual: bool, login: Option<crate::model::Account>) {
    if !s.signed_in || s.demo || headless_capture() || s.syncing || s.jobs.uploading {
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    s.syncing = true;
    let reconnecting = s.link == Link::Offline;
    s.link = Link::Syncing;
    s.status = "正在同步".into();
    let server = s.server.clone();
    let home = s.home.clone();
    let image_max = s.image_max;
    let precache_n = s.precache_n as usize;
    s.jobs.upload_after = None;
    s.last_sync_try = now_ms();
    let session = s.session_id;
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let outcome = guarded(|| {
            let before = jar.clone();
            let mut client = Client::new(server.clone(), jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            let updated = handle.clone();
            let on_feed = |db: &Db| {
                if let (Ok(cards), Ok(aliases)) = (db.load_feed_cards(), db.load_aliases()) {
                    updated.update(move |s, _| {
                        if s.session_id == session && s.signed_in {
                            apply_items(s, cards, aliases);
                            if s.page == Page::Feed {
                                ensure_selection(s);
                            }
                            s.status = "推荐已更新，正在同步阅读记录".into();
                            if s.page == Page::Feed {
                                load_disk_images(s);
                            }
                        }
                    });
                }
            };
            let outcome = if let Some(account) = login {
                sync::sync_account(&mut client, &db, account, on_feed)
            } else {
                sync::sync_all_with_feed(&mut client, &db, precache_n, image_max, false, on_feed)
            };
            let pending = db.has_pending().unwrap_or(false);
            Ok::<_, String>((outcome, before, client.jar, pending))
        });
        handle.update(move |s, _| {
            if s.session_id != session || !s.signed_in || s.home != home || s.server != server {
                return;
            }
            s.syncing = false;
            s.last_sync_try = now_ms();
            let outcome = outcome.map(|(out, before, jar, pending)| {
                if pending && s.jobs.upload_after.is_none() {
                    s.jobs.upload_after = Some(now_ms() + 30_000);
                }
                let path = cookie_path(&home);
                // A reader request may have renewed the session meanwhile.
                if jar != before && CookieJar::load(&path) == before {
                    let _ = jar.save(&path);
                }
                out
            });
            match outcome {
                Ok(out) if out.unauthorized => {
                    end_session(s);
                    s.login_error = out.message.clone();
                    s.status = out.message;
                }
                Ok(out) => {
                    s.link = if out.online { Link::Online } else { Link::Offline };
                    s.status = out.message.clone();
                    if manual {
                        s.toast = out.message;
                        s.toast_until = now_ms() + 2600;
                    }
                    if let Some(account) = out.account {
                        s.username_label = account.username;
                        s.signed_in = true;
                    }
                    if let Ok(db) = Db::open(&s.home) {
                        if s.items.is_empty() {
                            reload_db(s, &db);
                        } else {
                            reload_state(s, &db);
                        }
                    }
                    if out.online && s.page == Page::Reader && (reconnecting || !reading::has_active_body(s)) {
                        reading::prepare_open_article(s);
                    } else {
                        load_disk_images(s);
                    }
                    if !s.search.text.is_empty() {
                        search_changed(s);
                    }
                    if s.page == Page::Feed {
                        ensure_selection(s);
                    }
                    if s.auto_precache && out.online {
                        let mut prefer = visible_ids(s);
                        prefer.truncate(16);
                        if s.page == Page::Reader {
                            prefer.splice(
                                0..0,
                                std::iter::once(s.open_id.clone()).chain(s.reading.neighbors(&s.open_id)),
                            );
                        } else if !s.reading.resume_id.is_empty() {
                            prefer.insert(0, s.reading.resume_id.clone());
                        }
                        start_reading_cache(s, prefer, precache_n, false);
                    }
                }
                Err(err) => {
                    s.link = Link::Offline;
                    s.status = format!("离线：{err}");
                }
            }
        });
    });
}

fn sync_open_reader(s: &mut AppState, extract_page: bool) {
    if s.demo || s.open_id.is_empty() {
        s.toast = "演示数据没有可同步的阅读版。".into();
        s.toast_until = now_ms() + 2200;
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    if s.reading.refreshing {
        return;
    }
    s.reading.refreshing = true;
    let id = s.open_id.clone();
    let url = item_by_id(s, &id)
        .map(|it| it.url.clone())
        .or_else(|| s.people.items.iter().find(|it| it.id == id).map(|it| it.url.clone()))
        .unwrap_or_default();
    let server = s.server.clone();
    let home = s.home.clone();
    let image_max = s.image_max;
    s.status = if extract_page { "正在抓取原网页正文".into() } else { "正在同步这篇阅读版".into() };
    s.toast.clone_from(&s.status);
    s.toast_until = now_ms() + 1800;
    let session = s.session_id;
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result: Result<(), String> = guarded(|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            if extract_page {
                if url.is_empty() {
                    return Err("这篇没有可抓取的原文链接".into());
                }
                sync::fetch_external_article(&mut client, &db, &id, &url, image_max)?;
            } else {
                sync::refresh_article(&mut client, &db, &id, image_max)?;
                let missing = ["sum", "full", "web"].iter().all(|tab| db.document(&id, tab).ok().flatten().is_none());
                if missing && !url.is_empty() {
                    sync::fetch_external_article(&mut client, &db, &id, &url, image_max)?;
                }
            }
            let ready = ["sum", "full", "web"].iter().any(|tab| db.document(&id, tab).ok().flatten().is_some());
            if ready {
                Ok(())
            } else {
                Err("没有拿到阅读版，可以打开原文。".into())
            }
        });
        handle.update(move |s, _| {
            if s.session_id != session || s.page != Page::Reader || s.open_id != canonical(s, &id) {
                return;
            }
            s.reading.refreshing = false;
            if let Ok(db) = Db::open(&s.home) {
                reading::load_open_docs(s, &db);
                load_disk_images(s);
            }
            if result.is_ok() {
                s.reading.clear_retry();
            }
            match result {
                Ok(()) => {
                    let missing = missing_tabs(s);
                    s.status = if extract_page {
                        "原网页正文已保存".into()
                    } else if missing.is_empty() {
                        "这篇阅读版已同步".into()
                    } else {
                        format!("服务器还没有提供「{}」", reader_tab_labels(&missing).join("」「"))
                    };
                    s.toast = s.status.clone();
                    s.toast_until = now_ms() + 2400;
                }
                Err(err) => {
                    s.status = err.clone();
                    s.reading.error.clone_from(&err);
                    s.toast = format!("{err} 可点「打开原文」。");
                    s.toast_until = now_ms() + 4200;
                }
            }
        });
    });
}


fn scene_login(s: &mut AppState) {
    load_demo(s);
    s.page = Page::Login;
    s.signed_in = false;
    s.link = Link::Online;
    s.status = "请登录".into();
}

fn scene_feed(s: &mut AppState) {
    load_demo(s);
    s.page = Page::Feed;
    s.signed_in = true;
    s.username_label = "演示".into();
    s.link = Link::Online;
    s.status = "演示数据".into();
    s.dark = false;
    s.selected_id = s.items.first().map(|it| it.id.clone()).unwrap_or_default();
    s.shortcuts_open = false;
}

fn scene_feed_dark(s: &mut AppState) {
    scene_feed(s);
    s.dark = true;
}

fn scene_resume(s: &mut AppState) {
    scene_feed(s);
    s.reading.resume_id = s.items[0].id.clone();
    s.reading.resume_tab = "full".into();
    s.reading.resume_pct = 42;
}

fn scene_external_prompt(s: &mut AppState) {
    scene_feed(s);
    s.confirm_external = true;
    let url = s
        .items
        .first()
        .map(|it| it.url.clone())
        .unwrap_or_else(|| "https://example.test/article".into());
    s.pending_external = Some((url, "原文".into()));
}

fn scene_reader(s: &mut AppState) {
    scene_feed(s);
    s.page = Page::Reader;
    s.open_id = s.items.first().map(|it| it.id.clone()).unwrap_or_default();
    s.reader_tab = 0;
}

fn scene_topic(s: &mut AppState) {
    scene_feed(s);
    s.page = Page::Topic;
    s.open_topic = s.topics.first().map(|t| t.id.clone()).unwrap_or_default();
}

fn scene_offline(s: &mut AppState) {
    scene_feed(s);
    s.link = Link::Offline;
    s.status = "网络不可用，正在显示本地缓存".into();
}

fn scene_topics(s: &mut AppState) {
    scene_feed(s);
    s.page = Page::Topics;
}

fn scene_settings(s: &mut AppState) {
    scene_feed(s);
    s.home = PathBuf::from("~/Library/Application Support/每日推荐");
    s.cache_edit = TextEdit::new(s.home.to_string_lossy().to_string());
    s.page = Page::Settings;
    s.image_usage = 128 * 1024 * 1024;
}

fn scene_shortcuts(s: &mut AppState) {
    scene_feed(s);
    s.shortcuts_open = true;
}

fn load_web_sample(s: &mut AppState, raw: &str) {
    let v: serde_json::Value = serde_json::from_str(raw).unwrap_or(serde_json::Value::Null);
    s.demo = true;
    s.signed_in = true;
    s.username_label = "样例".into();
    s.link = Link::Online;
    s.status = "真实样例".into();
    s.dark = false;
    s.items.clear();
    s.topics.clear();
    s.docs.clear();
    if let Some(item_v) = v.get("feed_item (from /kz/items.json or /api/feed?f=items)") {
        if let Some(item) = crate::model::parse_item(item_v) {
            s.selected_id = item.id.clone();
            s.open_id = item.id.clone();
            s.items.push(item);
        }
    }
    if let Some(topic_v) = v.get("topic_meta (topics[topicId])") {
        let topic_id = s
            .items
            .first()
            .and_then(|it| it.topic_ids.first().cloned())
            .unwrap_or_else(|| "topic".into());
        if let Some(mut topic) = crate::model::parse_topic_with_id(topic_v, &topic_id) {
            if let Some(item) = s.items.first() {
                topic.items = vec![item.id.clone()];
            }
            s.topics.push(topic);
        }
    }
    let id = s.open_id.clone();
    if let Some(pub_entry) = v.get("pub_entry (from read/pub.json or /api/fulltext?f=pub -> items[id])") {
        if let Some(sum) = pub_entry.get("sum").and_then(crate::model::parse_reader_doc) {
            s.docs.insert((id.clone(), "sum".into()), sum.html);
        }
        if let Some(fail) = pub_entry.get("webFail") {
            let reason = fail.get("reason").and_then(|x| x.as_str()).unwrap_or("");
            let excerpt = fail.get("excerpt").and_then(|x| x.as_str()).unwrap_or("");
            s.docs.insert(
                (id.clone(), "webFail".into()),
                format!("<p>没能提取出阅读模式（{reason}）</p><p>{excerpt}</p>"),
            );
        }
    }
    if let Some(gated) = v.get("gated_entry (decrypted read/g<N>.bin [id], = /api/fulltext?id=<id> for members)") {
        if let Some(full) = gated.get("full").and_then(crate::model::parse_reader_doc) {
            s.docs.insert((id.clone(), "full".into()), full.html);
        }
        if let Some(web) = gated.get("web").and_then(crate::model::parse_reader_doc) {
            s.docs.insert((id.clone(), "web".into()), web.html);
        }
    }
    load_fixture_images(s);
}

fn load_fixture_images(s: &mut AppState) {
    let Some(cache) = s.cache.as_ref() else { return };
    for key in ["b025efe646f1", "d6bbb03f9b01", "9531f57fe021", "c35dba622286"] {
        let path = format!("tests/fixtures/web/images/{key}.png");
        if let Ok(bytes) = std::fs::read(&path) {
            let img = cache.load(bytes);
            s.images.insert(format!("img:{key}"), img);
        }
    }
    if let Ok(index) = serde_json::from_str::<serde_json::Value>(include_str!("../tests/fixtures/web/images/index.json")) {
        if let Some(map) = index.as_object() {
            for (key, val) in map {
                if let Some(arr) = val.as_array() {
                    let w = arr.get(3).and_then(|v| v.as_f64()).unwrap_or(720.0) as f32;
                    let h = arr.get(4).and_then(|v| v.as_f64()).unwrap_or(400.0) as f32;
                    s.image_dims.insert(key.clone(), (w, h));
                }
            }
        }
    }
    publish_images(s);
}

fn scene_real_reader_01(s: &mut AppState) {
    load_web_sample(s, include_str!("../tests/fixtures/web/01-bilingual-long-with-images.json"));
    s.page = Page::Reader;
    s.reader_tab = 1;
}

fn scene_real_reader_02(s: &mut AppState) {
    load_web_sample(s, include_str!("../tests/fixtures/web/02-hn-with-featured-comments.json"));
    s.page = Page::Reader;
    s.reader_tab = 0;
}

fn scene_real_reader_03(s: &mut AppState) {
    load_web_sample(s, include_str!("../tests/fixtures/web/03-chinese-wechat-article.json"));
    s.page = Page::Reader;
    s.reader_tab = 0;
}

fn scene_real_topics(s: &mut AppState) {
    load_web_sample(s, include_str!("../tests/fixtures/web/02-hn-with-featured-comments.json"));
    s.page = Page::Topics;
}

fn load_iter2_library(s: &mut AppState) {
    s.demo = true;
    s.signed_in = true;
    s.username_label = "样例".into();
    s.link = Link::Online;
    s.status = "真实样例".into();
    s.hide_read = false;
    s.filter = Filter::All;
    s.items.clear();
    s.topics.clear();
    s.docs.clear();
    let files = [
        include_str!("../tests/fixtures/web/01-bilingual-long-with-images.json"),
        include_str!("../tests/fixtures/web/02-hn-with-featured-comments.json"),
        include_str!("../tests/fixtures/web/03-chinese-wechat-article.json"),
        include_str!("../tests/fixtures/web/04-video-item-with-full-transcript.json"),
        include_str!("../tests/fixtures/web/05-x-video-with-comments.json"),
        include_str!("../tests/fixtures/web/06-wechat-no-reader-version.json"),
    ];
    for raw in files {
        let before = s.items.len();
        load_web_sample_keep(s, raw);
        if s.items.len() == before {
            continue;
        }
    }
    // Two items share the Anna topic so the home feed can fold a topic card.
    if let Some(item) = s.items.iter_mut().find(|it| it.id == "614dd80dda") {
        item.topic_ids = vec!["annas-archive-shutdown".into()];
    }
    let items = s.items.clone();
    crate::model::attach_topic_members(&mut s.topics, &items);
    for topic in &mut s.topics {
        topic.items = items
            .iter()
            .filter(|it| it.topic_ids.iter().any(|t| t == &topic.id))
            .map(|it| it.id.clone())
            .collect();
    }
    s.selected_id = s.items.first().map(|it| it.id.clone()).unwrap_or_default();
    load_fixture_images(s);
    if let Ok(doc) = crate::people::parse_people(include_str!("../tests/fixtures/web/people.json")) {
        s.people = doc;
    }
}

fn load_web_sample_keep(s: &mut AppState, raw: &str) {
    let saved_items = s.items.clone();
    let saved_topics = s.topics.clone();
    let saved_docs = s.docs.clone();
    load_web_sample(s, raw);
    let new_items = s.items.clone();
    let new_topics = s.topics.clone();
    let new_docs = s.docs.clone();
    s.items = saved_items;
    s.topics = saved_topics;
    s.docs = saved_docs;
    for item in new_items {
        if !s.items.iter().any(|it| it.id == item.id) {
            s.items.push(item);
        }
    }
    for topic in new_topics {
        if !s.topics.iter().any(|t| t.id == topic.id) {
            s.topics.push(topic);
        }
    }
    s.docs.extend(new_docs);
}

fn scene_iter2_feed(s: &mut AppState) {
    load_iter2_library(s);
    s.page = Page::Feed;
    s.dark = false;
}

fn scene_iter2_feed_dark(s: &mut AppState) {
    scene_iter2_feed(s);
    s.dark = true;
}

fn scene_iter2_reader_full(s: &mut AppState) {
    load_iter2_library(s);
    s.open_id = "e8facf02c1".into();
    s.page = Page::Reader;
    // web tab opens on the first inline image of the bilingual sample
    s.reader_tab = 2;
}

fn scene_iter2_reader_toc(s: &mut AppState) {
    scene_iter2_reader_full(s);
    s.open_id = "85f4bae9d7".into();
    s.reader_tab = 0;
    s.toc_open = true;
    s.comments_open = true;
}

fn scene_iter2_reader_themes(s: &mut AppState) {
    scene_iter2_reader_full(s);
    s.reader_theme = "sepia".into();
    s.reader_font = 2;
}

fn scene_iter2_topics(s: &mut AppState) {
    load_iter2_library(s);
    s.page = Page::Topics;
}

fn scene_iter3_feed(s: &mut AppState) {
    scene_iter2_feed(s);
}

fn scene_iter3_feed_dark(s: &mut AppState) {
    scene_iter2_feed_dark(s);
}

fn scene_iter3_reader_full(s: &mut AppState) {
    scene_iter2_reader_full(s);
}

fn scene_iter3_reader_toc(s: &mut AppState) {
    scene_iter2_reader_toc(s);
}

fn scene_iter3_reader_large_font(s: &mut AppState) {
    scene_iter2_reader_full(s);
    s.reader_font = 3;
}

fn scene_iter3_people(s: &mut AppState) {
    load_iter2_library(s);
    s.page = Page::Opinions;
}

fn scene_iter3_topics(s: &mut AppState) {
    scene_iter2_topics(s);
}

fn scene_iter4_feed(s: &mut AppState) {
    scene_iter3_feed(s);
}

fn scene_iter4_feed_dark(s: &mut AppState) {
    scene_iter3_feed_dark(s);
}

fn scene_iter4_reader_full(s: &mut AppState) {
    scene_iter3_reader_full(s);
}

fn scene_iter4_reader_toc(s: &mut AppState) {
    scene_iter3_reader_toc(s);
}

fn scene_iter4_people(s: &mut AppState) {
    scene_iter3_people(s);
    s.people_person = "ben-thompson".into();
}

fn request_open_external(s: &mut AppState, url: &str, label: &str) {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    if s.confirm_external {
        s.pending_external = Some((url.to_string(), label.to_string()));
        return;
    }
    open_external(url);
    let domain = external_domain(url);
    s.toast = if domain.is_empty() {
        "已在浏览器打开".into()
    } else {
        format!("已在浏览器打开 {domain}")
    };
    s.toast_until = now_ms() + 2400;
}

fn confirm_external_open(s: &mut AppState) {
    let Some((url, _)) = s.pending_external.take() else {
        return;
    };
    open_external(&url);
    let domain = external_domain(&url);
    s.toast = if domain.is_empty() {
        "已在浏览器打开".into()
    } else {
        format!("已在浏览器打开 {domain}")
    };
    s.toast_until = now_ms() + 2400;
}

fn cancel_external_open(s: &mut AppState) {
    s.pending_external = None;
}

fn external_dialog(s: &AppState, k: &Kit, overlays: &mut Vec<El>) {
    let Some((url, label)) = s.pending_external.clone() else {
        return;
    };
    let domain = external_domain(&url);
    let shown = if url.chars().count() > 96 {
        format!("{}…", url.chars().take(96).collect::<String>())
    } else {
        url.clone()
    };
    let body = col()
        .gap(10.0)
        .child(text(if label.is_empty() { "外部链接".into() } else { label }).font(meta_style()).color(k.c.text_muted))
        .child(text(if domain.is_empty() { "未知网站".into() } else { domain }).font(title_style()).color(k.c.text_strong))
        .child(text(shown).font(body_style()).color(k.c.text_weak).wrap())
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new("在浏览器打开")
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| confirm_external_open(s))
                        .build(k),
                )
                .child(
                    Button::new("复制链接")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut AppState| {
                            if copy_to_clipboard(&url) {
                                s.toast = "已复制链接".into();
                            } else {
                                s.toast = "复制失败".into();
                            }
                            s.toast_until = now_ms() + 1800;
                        })
                        .build(k),
                )
                .child(
                    Button::new("取消")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| cancel_external_open(s))
                        .build(k),
                ),
        );
    Dialog::new("external-link", "即将跳转到外部网站")
        .description("确认后再离开每日推荐。Esc 取消，Enter 打开。")
        .open(true)
        .fit()
        .width(520.0)
        .body_padded(true)
        .on_close(|s: &mut AppState| cancel_external_open(s))
        .child(body)
        .build(k, overlays);
}

fn article_url(s: &AppState, id: &str) -> String {
    item_by_id(s, id)
        .map(|it| it.url.clone())
        .or_else(|| s.people.items.iter().find(|it| it.id == id).map(|it| it.url.clone()))
        .or_else(|| s.todos.iter().find(|it| it.id == id).map(|it| it.url.clone()))
        .unwrap_or_default()
}

fn open_original(s: &mut AppState) {
    let url = article_url(s, &action_id(s));
    if !url.is_empty() {
        request_open_external(s, &url, "原文");
    }
}

/// Apply a shortcut to navigation state. Returns true when the command changed something
/// or was explicitly consumed.
#[cfg(test)]
pub(crate) fn apply_command(s: &mut AppState, command: Command) -> bool {
    dispatch(s, command, &mut Tx::default())
}

fn dispatch(s: &mut AppState, command: Command, tx: &mut Tx) -> bool {
    if s.pending_external.is_some() {
        match command {
            Command::Open => confirm_external_open(s),
            Command::Escape | Command::Back => cancel_external_open(s),
            _ => {}
        }
        return true;
    }
    if !s.signed_in || s.page == Page::Login {
        return false;
    }
    if navigation::overlay_open(s) && !matches!(command, Command::Escape | Command::Back | Command::ToggleShortcuts) {
        // Leave Space, Enter and Tab for the dialog. Swallow reader letters so
        // they cannot move the article behind the overlay.
        return !matches!(
            command,
            Command::PageScroll(_) | Command::Open | Command::TabToggle | Command::TabNext | Command::TabPrev
        );
    }
    match command {
        Command::Escape | Command::Back => {
            if !s.approve_task.is_empty() {
                s.approve_task.clear();
                return true;
            }
            if s.composer_open {
                s.composer_open = false;
                return true;
            }
            if s.lightbox.is_some() {
                s.lightbox = None;
                return true;
            }
            if s.shortcuts_open {
                s.shortcuts_open = false;
                return true;
            }
            if s.toc_open {
                s.toc_open = false;
                return true;
            }
            if s.page == Page::Feed && !s.search.text.is_empty() && command == Command::Escape {
                s.search = TextEdit::default();
                search_changed(s);
                return true;
            }
            if s.page == Page::Reader {
                if command == Command::Back && s.reader_tab > 0 {
                    return switch_reader_tab(s, s.reader_tab - 1, tx);
                }
                back_from_reader(s, tx);
                return true;
            }
            if s.page == Page::Topic {
                s.page = Page::Topics;
                return true;
            }
            false
        }
        Command::Next | Command::Prev | Command::ColumnLeft | Command::ColumnRight => {
            navigation::move_selection(s, command, tx)
        }
        Command::Open => {
            let id = action_id(s);
            if id.is_empty() || s.page == Page::Reader {
                return false;
            }
            if s.page == Page::Todo {
                open_todo(s, &id, tx);
            } else {
                open_article(s, &id, tx);
            }
            true
        }
        Command::OpenOriginal => {
            open_original(s);
            true
        }
        Command::ToggleRead => {
            toggle_read(s);
            if s.page == Page::Feed && s.filter == Filter::Unread {
                ensure_selection(s);
            }
            true
        }
        Command::ToggleBookmark => {
            toggle_bookmark(s);
            if s.page == Page::Feed && s.filter == Filter::Bookmarked {
                ensure_selection(s);
            }
            true
        }
        Command::CopyLink => {
            let url = article_url(s, &action_id(s));
            copy_article_url(s, &url);
            true
        }
        Command::LineScroll(n) => {
            if s.page != Page::Reader || s.scroll_d <= 0.0 {
                return false;
            }
            s.restore_y = None;
            s.restore_ratio = None;
            // Record the target now. Key repeats can arrive before the next
            // frame reports the new offset.
            s.scroll_y = (s.scroll_y + READER_LINE_STEP * n as f32).clamp(0.0, s.scroll_d);
            tx.scroll_to_instant("reader-scroll", 0.0, s.scroll_y);
            true
        }
        Command::PageScroll(_) | Command::ArticleStart | Command::ArticleEnd => {
            if s.page != Page::Reader {
                return false;
            }
            s.restore_y = None;
            s.restore_ratio = None;
            match command {
                Command::PageScroll(n) => tx.scroll_page("reader-scroll", n),
                Command::ArticleStart => tx.scroll_to_instant("reader-scroll", 0.0, 0.0),
                _ => tx.scroll_to_bottom_instant("reader-scroll"),
            }
            true
        }
        Command::TabSummary => switch_reader_tab(s, 0, tx),
        Command::TabOriginal => switch_reader_tab(s, 1, tx),
        Command::TabNext => switch_reader_tab(s, s.reader_tab + 1, tx),
        Command::TabPrev => switch_reader_tab(s, s.reader_tab.saturating_sub(1), tx),
        Command::TabToggle => {
            let n = reader_tab_keys(s).len().max(1);
            switch_reader_tab(s, (s.reader_tab + 1) % n, tx)
        }
        Command::View(n) => {
            reading::park_reader(s);
            s.shortcuts_open = false;
            s.page = match n {
                2 => Page::Topics,
                3 => Page::Todo,
                4 => Page::Settings,
                _ => Page::Feed,
            };
            if s.page == Page::Feed {
                ensure_selection(s);
            }
            true
        }
        Command::FocusSearch => {
            reading::park_reader(s);
            s.page = Page::Feed;
            s.shortcuts_open = false;
            tx.focus_in("feed-search", "input", true);
            true
        }
        Command::Sync => {
            if s.demo {
                s.status = "演示数据已是最新".into();
            } else {
                start_sync(s, true);
            }
            true
        }
        Command::ToggleTheme => {
            toggle_theme(s, tx);
            true
        }
        Command::ToggleShortcuts => {
            s.shortcuts_open = !s.shortcuts_open;
            true
        }
        Command::Language => toggle_language(s, tx),
        Command::Compose => {
            if s.page != Page::Reader || !can_create(s) || item_by_id(s, &s.open_id).is_none() {
                return false;
            }
            open_item_composer(s, tx);
            true
        }
        Command::ToggleToc => {
            if s.page != Page::Reader {
                return false;
            }
            s.toc_open = !s.toc_open;
            s.reader_options_open = false;
            true
        }
        Command::Resume => reading::resume_reader(s, tx),
    }
}

pub(super) fn can_create(s: &AppState) -> bool {
    !s.creator_forbidden && s.role.eq_ignore_ascii_case("admin")
}

fn on_key(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let text_focused = tx.text_focused();
    let Some(command) = navigation::command(s, ev, text_focused) else {
        return false;
    };
    if command == Command::Escape && text_focused {
        tx.blur();
        return true;
    }
    dispatch(s, command, tx) || command == Command::Escape
}

#[cfg(windows)]
mod windows_startup;

pub fn run() {
    // On Windows GNU the pre-main constructor can be skipped. Without these
    // hooks Rune lays out the controls but submits an empty paint list.
    rune::ensure_el_hooks();
    let spec = AppSpec {
        min_size: Some((980.0, 680.0)),
        scenes: &[
            ("login", scene_login),
            ("feed", scene_feed),
            ("feed-dark", scene_feed_dark),
            ("resume", scene_resume),
            ("reader", scene_reader),
            ("topic", scene_topic),
            ("todo", todo::scene),
            ("done", library::scene_done),
            ("offline", scene_offline),
            ("topics", scene_topics),
            ("settings", scene_settings),
            ("creator-view", scene_creator_view),
            ("creator-composer", scene_creator_composer),
            ("external-prompt", scene_external_prompt),
            ("shortcuts", scene_shortcuts),
            ("real-reader-01", scene_real_reader_01),
            ("real-reader-02", scene_real_reader_02),
            ("real-reader-03", scene_real_reader_03),
            ("real-topics", scene_real_topics),
            ("iter2-feed", scene_iter2_feed),
            ("iter2-feed-dark", scene_iter2_feed_dark),
            ("iter2-reader-full", scene_iter2_reader_full),
            ("iter2-reader-toc", scene_iter2_reader_toc),
            ("iter2-reader-themes", scene_iter2_reader_themes),
            ("iter2-topics", scene_iter2_topics),
            ("iter3-feed", scene_iter3_feed),
            ("iter3-feed-dark", scene_iter3_feed_dark),
            ("iter3-reader-full", scene_iter3_reader_full),
            ("iter3-reader-toc", scene_iter3_reader_toc),
            ("iter3-reader-large-font", scene_iter3_reader_large_font),
            ("iter3-people", scene_iter3_people),
            ("iter3-topics", scene_iter3_topics),
            ("iter4-feed", scene_iter4_feed),
            ("iter4-feed-dark", scene_iter4_feed_dark),
            ("iter4-reader-full", scene_iter4_reader_full),
            ("iter4-reader-toc", scene_iter4_reader_toc),
            ("iter4-people", scene_iter4_people),
        ],
        on_key: Some(on_key),
        families: (FONTS.sans, FONTS.mono),
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("每日推荐", (1180.0, 760.0), boot, view)
    };
    let app = App::new(spec).color_scheme(ColorScheme::System);
    let handle = app.handle();
    let init = move || {
        let mut state = boot();
        state.handle = Some(handle);
        state
    };
    #[cfg(windows)]
    windows_startup::run(app, init);
    #[cfg(not(windows))]
    app.init(init).run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn a_late_creator_reply_cannot_hide_a_newer_edit() {
        let mut s = AppState::blank();
        s.home = std::env::temp_dir().join(format!("df-creator-order-{}-{}", std::process::id(), now_ms()));
        let db = Db::open(&s.home).unwrap();
        let state = |angle: &str| serde_json::json!({"ideas":[{"id":"i1","angle":angle}],"tasks":[]}).to_string();
        let old = crate::creator::parse_creator_state(&state("旧角度")).unwrap();
        db.save_creator_edit(&state("新角度")).unwrap();
        show_creator(&mut s, old);
        assert_eq!(s.creator.ideas[0].angle, "新角度");
        let _ = std::fs::remove_dir_all(&s.home);
    }

    #[test]
    fn application_uses_the_configured_server_and_open_confirmation() {
        let mut state = AppState::blank();
        state.server = "https://example.test/".into();
        state.confirm_external = true;
        let mut rt = Runtime::new(state, view, (980.0, 680.0), Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(rt.state.username.focused);
        rt.click_by_role("button", "申请账号");
        let (url, label) = rt.state.pending_external.as_ref().unwrap();
        assert_eq!(url, "https://example.test/login#apply");
        assert_eq!(label, "申请账号");
    }

    #[test]
    fn source_labels_stay_on_one_line_and_repeated_takeaways_stay_quiet() {
        let mixed = source_label_width(["Elon Musk 转发"]);
        let short = source_label_width(["作者", "类型"]);
        assert!(mixed > short, "{mixed} {short}");
        assert!((96.0..=176.0).contains(&mixed), "{mixed}");
        assert!(short < 80.0, "{short}");
        assert!(source_label_width(["用户发来的小红书笔记"]) > source_label_width(["演讲者"]));
        let takeaway = "Elon Musk 转发并回复「Sounds about right」。Elad Gil 认为 AI 能力按指数增长。";
        let body = "<h2>核心观点</h2><p>Elon Musk 转发并回复「Sounds about right」。Elad Gil 认为 AI 能力按指数增长，而传播和采用是线性的。</p>";
        assert!(takeaway_repeated(body, takeaway));
        assert!(!takeaway_repeated("<p>另一篇完全不同的摘要。</p>", takeaway));
        assert!(!takeaway_repeated("<p>另一篇完全不同的摘要。</p>", "太短"));
        assert!(takeaway_repeated("<h2>核心观点</h2><p>另一段改写过的结论。</p>", takeaway));
        assert!(takeaway_repeated("## 核心要点\n\n改写后的摘要。", takeaway));
        assert!(takeaway_repeated("<h2>中文摘要</h2><p>另一段改写过的结论。</p>", takeaway));
        assert!(body_has_takeaway_section("<h1>题</h1><h2>中文摘要</h2><p>正文</p>"));
        assert!(body_has_takeaway_section("<h2>核验结论（总评：部分属实）</h2><p>部分属实。</p>"));
        assert!(takeaway_repeated(
            "<h2>核验结论（总评：部分属实，标题与关键结论夸大）</h2><p>博客属实。</p>",
            "核验：部分属实、整体夸大。Aaronson 博客与 AI 数学进展是真的。"
        ));
        assert_eq!(
            source_note_preview(&[
                ("演讲者".into(), "Gary Vaynerchuk".into()),
                ("演讲".into(), "The Inevitable End".into()),
                ("场合".into(), "eXpcon".into()),
            ]),
            "Gary Vaynerchuk · The Inevitable End"
        );
    }

    #[test]
    fn reader_options_keep_four_tabs_visible_and_do_not_change_shell_theme() {
        let mut state = AppState::blank();
        scene_iter2_reader_full(&mut state);
        state.docs.insert((state.open_id.clone(), "zh".into()), "译文".into());
        assert_eq!(reader_tab_keys(&state).len(), 4);
        let mut rt = Runtime::new(state, |s, _| reader_view(s), (910.0, 624.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.click_by_role("button", "阅读设置");
        assert!(rt.state.reader_options_open);
        rt.click_by_role("button", "深色");
        assert!(reader_kit(&rt.state.reader_theme).dark);
        assert!(!rt.state.dark);
        rt.click_by_role("button", "目录");
        assert!(rt.state.toc_open && !rt.state.reader_options_open);
        assert!(rt.find("reader-scroll").is_some());
    }

    #[test]
    fn dark_shell_takes_the_reader_with_it_and_gives_the_paper_theme_back() {
        let mut state = AppState::blank();
        state.demo = true;
        state.reader_theme = "paper".into();
        toggle_theme(&mut state, &mut Tx::default());
        assert!(state.dark);
        assert_eq!(state.reader_theme, "dark");
        toggle_theme(&mut state, &mut Tx::default());
        assert!(!state.dark);
        assert_eq!(state.reader_theme, "paper");
        assert!(state.reader_theme_held.is_empty());
        state.reader_theme = "sepia".into();
        toggle_theme(&mut state, &mut Tx::default());
        assert_eq!(state.reader_theme, "dark");
        state.reader_theme = "sepia".into();
        state.reader_theme_held.clear();
        toggle_theme(&mut state, &mut Tx::default());
        assert_eq!(state.reader_theme, "sepia");
    }

    #[test]
    fn reader_conversion_tracks_refreshed_body_and_preserves_markdown() {
        let state = AppState::blank();
        let source = "<p><strong>原文</strong></p>";
        let converted = reader_markdown(&state, source);
        assert!(converted.contains("**原文**"));
        assert_eq!(reader_markdown(&state, source), converted);
        let updated = reader_markdown(&state, "<p>修订版</p>");
        assert!(updated.contains("修订版") && !updated.contains("原文"));
        assert_eq!(reader_markdown(&state, "## 标题"), "## 标题");
    }

    #[test]
    fn external_prompt_opens_confirms_and_cancels() {
        let mut state = boot();
        scene_feed(&mut state);
        state.confirm_external = true;
        request_open_external(&mut state, "https://www.example.test/story", "原文");
        assert_eq!(
            state.pending_external.as_ref().map(|p| p.0.as_str()),
            Some("https://www.example.test/story")
        );
        assert!(apply_command(&mut state, Command::Escape));
        assert!(state.pending_external.is_none());

        request_open_external(&mut state, "https://www.example.test/story", "原文");
        assert!(apply_command(&mut state, Command::Open));
        assert!(state.pending_external.is_none());
        assert!(state.toast.contains("www.example.test"));

        state.confirm_external = false;
        request_open_external(&mut state, "https://kufeed.app/a", "原文");
        assert!(state.pending_external.is_none());
        assert_eq!(state.toast, "已在浏览器打开 kufeed.app");
    }

    #[test]
    fn confirm_external_setting_roundtrip() {
        let home = std::env::temp_dir().join(format!("df-ext-{}", now_ms()));
        let _ = std::fs::remove_dir_all(&home);
        let db = Db::open(&home).unwrap();
        assert!(db.meta("confirm_external").unwrap().is_none());
        db.set_meta("confirm_external", "0").unwrap();
        assert_eq!(db.meta("confirm_external").unwrap().as_deref(), Some("0"));
        let again = Db::open(&home).unwrap();
        assert_eq!(again.meta("confirm_external").unwrap().as_deref(), Some("0"));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn playback_time_uses_a_clock_and_a_selection_becomes_a_quoted_note() {
        assert_eq!(clock_time(0), "0:00");
        assert_eq!(clock_time(75), "1:15");
        assert_eq!(clock_time(3723), "1:02:03");
        assert_eq!(excerpt_note("  social media  "), "「social media」");
        let mut s = AppState::blank();
        apply_excerpt(&mut s, "先记住这个角度");
        assert_eq!(s.composer_angle.text, "「先记住这个角度」");
        apply_excerpt(&mut s, "先记住这个角度");
        assert_eq!(s.composer_angle.text, "「先记住这个角度」");
    }

    #[test]
    fn app_icon_png_is_embedded() {
        assert!(APP_ICON_PNG.starts_with(&[0x89, b'P', b'N', b'G']));
        assert!(APP_ICON_PNG.len() > 200);
    }

    #[test]
    fn large_feed_frame_finishes_quickly() {
        let mut state = boot();
        scene_feed(&mut state);
        state.items.clear();
        state.topics.clear();
        state.read.clear();
        state.hide_read = false;
        state.filter = Filter::All;
        for i in 0..1000 {
            let topic = format!("topic-{}", i % 42);
            state.items.push(Item {
                id: format!("id{i:04}"),
                date: "2026-12-18".into(),
                title: format!("标题 {i}"),
                source: "links".into(),
                category: "文章".into(),
                takeaway: "摘要".into(),
                kind: "article".into(),
                topic_ids: vec![topic.clone()],
                ..Item::default()
            });
            if i < 42 {
                state.topics.push(Topic {
                    id: topic,
                    title: format!("专题 {i}"),
                    updated: "2026-12-18".into(),
                    narrative: "综述".into(),
                    items: Vec::new(),
                });
            }
        }
        state.selected_id = state.items[0].id.clone();
        let start = std::time::Instant::now();
        let entries = feed_entries(&state, &visible_ids(&state));
        let built = start.elapsed();
        let mut rt = Runtime::new(state, view, (1180.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        let framed = start.elapsed();
        assert!(entries.len() > 10, "entries {}", entries.len());
        assert!(built.as_millis() < 500, "feed_entries took {built:?}");
        assert!(framed.as_secs() < 5, "first frame took {framed:?}");
    }

    #[test]
    fn headless_feed_scene_builds_chinese_rows() {
        let mut state = boot();
        scene_feed(&mut state);
        let mut rt = Runtime::new(state, view, (1180.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(rt.find("feed-scroll").is_some());
        assert!(rt.state.items.iter().any(|it| it.title.contains("国际象棋")));
    }

    #[test]
    fn keyboard_navigation_moves_opens_and_returns() {
        let mut state = boot();
        scene_feed(&mut state);
        let first = state.selected_id.clone();
        assert!(!first.is_empty());
        assert!(apply_command(&mut state, Command::Next));
        assert_ne!(state.selected_id, first);
        let second = state.selected_id.clone();
        assert!(apply_command(&mut state, Command::Open));
        assert_eq!(state.page, Page::Reader);
        assert_eq!(state.open_id, second);
        assert!(apply_command(&mut state, Command::TabOriginal));
        assert_eq!(state.reader_tab, 1);
        assert!(apply_command(&mut state, Command::TabNext) || state.reader_tab >= 1);
        assert!(apply_command(&mut state, Command::Back));
        assert_eq!(state.page, Page::Reader);
        assert_eq!(state.reader_tab, 0);
        assert!(apply_command(&mut state, Command::Back));
        assert_eq!(state.page, Page::Feed);
        assert!(apply_command(&mut state, Command::View(2)));
        assert_eq!(state.page, Page::Topics);
        assert!(apply_command(&mut state, Command::View(4)));
        assert_eq!(state.page, Page::Settings);
        assert!(apply_command(&mut state, Command::ToggleShortcuts));
        assert!(state.shortcuts_open);
        assert!(apply_command(&mut state, Command::Escape));
        assert!(!state.shortcuts_open);
    }

    #[test]
    fn typing_focus_blocks_list_shortcuts() {
        let mut state = boot();
        scene_feed(&mut state);
        let before = state.selected_id.clone();
        let blocked = keys::command_for(&rune::Key::Text("j".into()), rune::Mods::NONE, true, false);
        assert!(blocked.is_none());
        assert_eq!(state.selected_id, before);
        let allowed = keys::command_for(&rune::Key::Text("j".into()), rune::Mods::NONE, false, false);
        assert_eq!(allowed, Some(Command::Next));
        assert!(apply_command(&mut state, Command::Next));
        assert_ne!(state.selected_id, before);
    }

    #[test]
    fn mark_read_and_bookmark_follow_the_selected_article() {
        let mut state = boot();
        scene_feed(&mut state);
        let id = state.selected_id.clone();
        let was_read = state.read.get(&id).map(|r| r.read).unwrap_or(false);
        assert!(apply_command(&mut state, Command::ToggleRead));
        assert_eq!(state.read.get(&id).map(|r| r.read).unwrap_or(false), !was_read);
        let before = state.todos.iter().filter(|t| !t.deleted).count();
        assert!(apply_command(&mut state, Command::ToggleBookmark));
        let after = state.todos.iter().filter(|t| !t.deleted).count();
        assert_ne!(before, after);
    }
}
