use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use rune::{
    col, el, icon, row, text, App, AppHandle, AppSpec, Color, ColorScheme, Cx, El, GrowthSpec, Icon,
    Image, ImageCache, Key, KeyEvent, ScrollPos, ScrollSpec, SurfaceFit, TextEdit, TextStyle, Tx,
    Waker,
};
use rune_kit::{
    math, Button, ButtonVariant, ControlSize, Dialog, Kit, Markdown, MissingImage, PaletteSeed,
    MarkdownStyle, SegmentedControl, Switch, TextInput, glyphs,
};

use crate::keys::{self, Command};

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
use crate::sync;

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
    server_edit: TextEdit,
    precache_edit: TextEdit,
    image_max_edit: TextEdit,
    cache_edit: TextEdit,
    math: math::Client,
    items: Vec<Item>,
    topics: Vec<Topic>,
    read: HashMap<String, ReadRec>,
    todos: Vec<TodoItem>,
    docs: HashMap<(String, String), String>,
    images: HashMap<String, Image>,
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
    restore_y: Option<f32>,
    last_progress_save: i64,
    syncing: bool,
    last_sync_try: i64,
    caching: bool,
    cache_done: usize,
    cache_total: usize,
    composer_error: String,
    reader_from_people: bool,
    deep_only: bool,
    comments_open: bool,
    toc_open: bool,
    lightbox: Option<(String, String)>,
    reader_font: u8,
    reader_theme: String,
    reader_opened_at: i64,
    precache_all: bool,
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
            server_edit: TextEdit::new(DEFAULT_SERVER),
            precache_edit: TextEdit::new("30"),
            image_max_edit: TextEdit::new("500"),
            cache_edit: TextEdit::new(""),
            math: math::Client::default(),
            items: Vec::new(),
            topics: Vec::new(),
            read: HashMap::new(),
            todos: Vec::new(),
            docs: HashMap::new(),
            images: HashMap::new(),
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
            restore_y: None,
            last_progress_save: 0,
            syncing: false,
            last_sync_try: 0,
            caching: false,
            cache_done: 0,
            cache_total: 0,
            composer_error: String::new(),
            reader_from_people: false,
            deep_only: false,
            comments_open: false,
            toc_open: false,
            lightbox: None,
            reader_font: 1,
            reader_theme: "paper".into(),
            reader_opened_at: 0,
            precache_all: false,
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
    s.home = app_home();
    s.cache_edit = TextEdit::new(s.home.to_string_lossy().to_string());
    if let Ok(db) = Db::open(&s.home) {
        s.reader_font = db.meta("reader_font").ok().flatten().and_then(|v| v.parse().ok()).unwrap_or(1);
        s.reader_theme = db.meta("reader_theme").ok().flatten().unwrap_or_else(|| "paper".into());
        s.hide_read = db.meta("hide_read").ok().flatten().as_deref() != Some("0");
        s.confirm_external = db.meta("confirm_external").ok().flatten().as_deref() != Some("0");
        if s.hide_read {
            s.filter = Filter::Unread;
        }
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
        if let Ok(Some(n)) = db.meta("precache_n") {
            s.precache_n = n.parse().unwrap_or(DEFAULT_PRECACHE);
        }
        s.precache_edit = TextEdit::new(s.precache_n.to_string());
        s.auto_precache = db.meta("auto_precache").ok().flatten().as_deref() != Some("0");
        if let Ok(Some(n)) = db.meta("image_max") {
            s.image_max = n.parse().unwrap_or(DEFAULT_IMAGE_MAX);
        }
        s.image_max_edit = TextEdit::new((s.image_max / (1024 * 1024)).max(1).to_string());
        reload_db(&mut s, &db);
        s.image_usage = db.image_usage().unwrap_or(0);
    }
    let jar = CookieJar::load(&cookie_path(&s.home));
    if !jar.is_empty() && !s.items.is_empty() {
        s.signed_in = true;
        s.page = Page::Feed;
        s.username_label = db_user(&s.home);
        s.link = Link::Syncing;
        s.status = "正在恢复会话".into();
    } else if !jar.is_empty() {
        s.signed_in = true;
        s.page = Page::Feed;
        s.link = Link::Syncing;
        s.status = "正在恢复会话".into();
    }
    s
}

fn db_user(home: &PathBuf) -> String {
    Db::open(home)
        .ok()
        .and_then(|db| db.meta("username").ok().flatten())
        .unwrap_or_default()
}

fn cookie_path(home: &PathBuf) -> PathBuf {
    home.join("session.cookies.json")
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

fn reload_db(s: &mut AppState, db: &Db) {
    s.items = db.load_feed_cards().unwrap_or_default();
    s.topics = db.load_topics().unwrap_or_default();
    s.read = db.load_read().unwrap_or_default();
    s.todos = db.load_todos().unwrap_or_default();
    s.docs = if s.open_id.is_empty() {
        HashMap::new()
    } else {
        db.load_documents_for(&s.open_id).unwrap_or_default()
    };
    s.image_usage = db.image_usage().unwrap_or(0);
    s.progress = db.load_progress().unwrap_or_default();
    if let Ok(Some(raw)) = db.meta("people_json") {
        if let Ok(doc) = crate::people::parse_people(&raw) {
            s.people = doc;
        }
    }
    s.role = db.meta("role").ok().flatten().unwrap_or_default();
    s.creator_forbidden = db.meta("creator_forbidden").ok().flatten().as_deref() == Some("1");
    if let Ok(Some(raw)) = db.meta("creator_state") {
        if let Ok(state) = crate::creator::parse_creator_state(&raw) {
            s.creator = state;
        }
    }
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

fn load_disk_images(s: &mut AppState) {
    let Some(cache) = s.cache.as_ref() else { return };
    let Ok(db) = Db::open(&s.home) else { return };
    let items = s.items.clone();
    let wanted: Vec<String> = if s.page == Page::Reader {
        visible_ids(s)
    } else {
        visible_ids(s)
    };
    let mut loaded = 0usize;
    for item in items.iter().filter(|it| wanted.iter().any(|id| id == &it.id) || it.id == s.open_id) {
        if loaded >= 24 && item.id != s.open_id {
            continue;
        }
        let Some(path) = item.media_path() else { continue };
        let url = absolute_url(&s.server, path);
        let key = fnv_key(&url);
        if let Ok(Some(file)) = db.touch_image(&key) {
            if let Ok(bytes) = std::fs::read(file) {
                let img = cache.load(bytes);
                s.images.insert(url, img);
                loaded += 1;
            }
        }
    }
    if !s.open_id.is_empty() {
        for tab in ["sum", "full", "web"] {
            if let Some(body) = s.docs.get(&(s.open_id.clone(), tab.into())) {
                for key in crate::html::parse_html(body).image_keys() {
                    let url = format!("img:{key}");
                    let disk = fnv_key(&url);
                    if let Ok(Some(file)) = db.touch_image(&disk) {
                        if let Ok(bytes) = std::fs::read(file) {
                            let img = cache.load(bytes);
                            s.images.insert(url, img);
                        }
                    }
                }
            }
        }
    }
    publish_images(s);
}

fn poll(s: &mut AppState, now: f64, _tx: &mut Tx) -> bool {
    let math_ready = s.math.changed();
    if s.demo || headless_capture() {
        return math_ready;
    }
    if !s.toast.is_empty() && now_ms() > s.toast_until {
        s.toast.clear();
        return true;
    }
    if s.page == Page::Reader && !s.open_id.is_empty() {
        let stamp = now_ms();
        if stamp - s.last_progress_save > 1500 && s.scroll_d > 0.0 {
            s.last_progress_save = stamp;
            persist_progress(s);
        }
        maybe_auto_read(s, stamp);
    }
    let _ = now;
    if s.signed_in && !s.syncing && !s.caching && now_ms() - s.last_sync_try > 5 * 60 * 1000 {
        start_sync(s, false);
        return true;
    }
    math_ready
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
            bg: rune::hex("#f3eee6").unwrap_or(rune::Color::WHITE),
            fg: rune::hex("#241e18").unwrap_or(rune::Color::BLACK),
            accent: rune::hex("#8f3d2e").unwrap_or(rune::Color::BLACK),
        }
    };
    Kit::from_palette(seed)
}

fn title_style() -> TextStyle {
    TextStyle::new(16.0, 620.0).lh(22.0)
}

fn reader_title_style() -> TextStyle {
    TextStyle::new(28.0, 650.0).lh(36.0)
}

fn body_style() -> TextStyle {
    TextStyle::new(14.0, 400.0).lh(23.0)
}

fn reader_px(s: &AppState) -> f32 {
    crate::html::reader_font_px(s.reader_font)
}

fn reader_body_style(s: &AppState) -> TextStyle {
    let px = reader_px(s);
    TextStyle::new(px, 400.0).lh(px * 1.7)
}

fn reader_heading_style(s: &AppState, level: u8) -> TextStyle {
    let px = reader_px(s);
    let size = if level <= 1 {
        px + 8.0
    } else if level == 2 {
        px + 4.0
    } else {
        px + 2.0
    };
    TextStyle::new(size, 650.0).lh(size * 1.35)
}

fn reader_md_style(s: &AppState, k: &Kit) -> MarkdownStyle {
    let px = reader_px(s);
    let body = TextStyle::new(px, 400.0).lh(px * 1.7);
    MarkdownStyle::from_kit(k)
        .body_font(body)
        .heading_font(1, TextStyle::new(px + 8.0, 650.0).lh((px + 8.0) * 1.3))
        .heading_font(2, TextStyle::new(px + 4.0, 640.0).lh((px + 4.0) * 1.3))
        .heading_font(3, TextStyle::new(px + 2.0, 620.0).lh((px + 2.0) * 1.3))
        .code_block_font(TextStyle::new((px - 1.0).max(12.0), 400.0).lh(px * 1.5))
}

fn meta_style() -> TextStyle {
    TextStyle::new(12.0, 450.0).lh(16.0)
}

fn hairline(s: &AppState, k: &Kit) -> Color {
    if s.dark {
        k.alpha(k.c.text_strong, 0.10)
    } else {
        k.alpha(k.c.text_strong, 0.08)
    }
}

fn card_fill(s: &AppState, k: &Kit) -> Color {
    if s.dark {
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

static ICON_FEED: Icon = Icon {
    name: "df-feed",
    view: 16.0,
    body: r#"<rect x="2.5" y="2.5" width="11" height="11" rx="1.6" stroke="currentColor"/><path d="M5 6H11M5 8.5H11M5 11H8.5" stroke="currentColor" stroke-linecap="round"/>"#,
};
static ICON_TOPIC: Icon = Icon {
    name: "df-topic",
    view: 16.0,
    body: r#"<path d="M3 4.5H13M3 8H13M3 11.5H9.5" stroke="currentColor" stroke-linecap="round"/><circle cx="12.2" cy="11.5" r="1.3" fill="currentColor"/>"#,
};
static ICON_TODO: Icon = Icon {
    name: "df-todo",
    view: 16.0,
    body: r#"<path d="M4 3.5H12V13L8 10.6L4 13V3.5Z" stroke="currentColor" stroke-linejoin="round"/>"#,
};
static ICON_SETTINGS: Icon = Icon {
    name: "df-settings",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="2.1" stroke="currentColor"/><path d="M8 2.4V4M8 12V13.6M2.4 8H4M12 8H13.6M4.1 4.1L5.2 5.2M10.8 10.8L11.9 11.9M11.9 4.1L10.8 5.2M5.2 10.8L4.1 11.9" stroke="currentColor" stroke-linecap="round"/>"#,
};
const APP_ICON_PNG: &[u8] = include_bytes!("../assets/app-icon-64.png");
const APP_ICON_KEY: &str = "app://icon";

pub fn view(s: &AppState, _cx: &mut Cx<AppState>) -> El {
    let k = kit_of(s);
    let body = match s.page {
        Page::Login => login_view(s, &k),
        _ => shell(s, &k),
    };
    let frame = col().w_full().h_full().fill(k.c.page).child(body);
    let mut overlays = Vec::new();
    if s.shortcuts_open {
        shortcuts_dialog(s, &k, &mut overlays);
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

fn shell(s: &AppState, k: &Kit) -> El {
    row()
        .w_full()
        .h_full()
        .key_layer(|s: &mut AppState, ev: &KeyEvent, tx: &mut Tx| {
            if s.page == Page::Reader
                && matches!(ev.key, Key::Tab)
                && !ev.mods.shift
                && !tx.text_focused()
            {
                let n = reader_tab_keys(s).len().max(1);
                s.reader_tab = (s.reader_tab + 1) % n;
                return true;
            }
            false
        })
        .child(sidebar(s, k))
        .child(
            col()
                .grow(1.0)
                .min_h(0.0)
                .h_full()
                .child(header(s, k))
                .child(page_body(s, k)),
        )
}

fn sidebar(s: &AppState, k: &Kit) -> El {
    let unread = s
        .items
        .iter()
        .filter(|it| !s.read.get(&it.id).map(|r| r.read).unwrap_or(false))
        .count();
    let todos = s.todos.iter().filter(|t| !t.deleted).count();
    let current = match s.page {
        Page::Reader => Page::Feed,
        Page::Topic => Page::Topics,
        other => other,
    };
    col()
        .w(228.0)
        .h_full()
        .fill(if s.dark { k.c.layer_01 } else { rune::hex("#efe8dc").unwrap_or(k.c.layer_01) })
        .border_sides([0.0, 1.0, 0.0, 0.0], hairline(s, k))
        .padding(14.0)
        .gap(6.0)
        .child(
            row()
                .gap(10.0)
                .items_center()
                .px(6.0)
                .py(6.0)
                .child(app_icon_el(s))
                .child(
                    col()
                        .gap(1.0)
                        .child(text("每日推荐").font(TextStyle::new(15.0, 650.0).lh(20.0)).color(k.c.text_strong))
                        .child(text("本地优先阅读").font(meta_style()).color(k.c.text_muted)),
                ),
        )
        .child(el().h(8.0))
        .child(nav_item(s, k, "全部推荐", &ICON_FEED, Page::Feed, current, Some(unread)))
        .child(kind_nav(s, k, "文章", "article"))
        .child(kind_nav(s, k, "视频", "video"))
        .child(kind_nav(s, k, "播客", "podcast"))
        .child(kind_nav(s, k, "帖子", "post"))
        .child(kind_nav(s, k, "在追", "series"))
        .child(kind_nav(s, k, "读书", "book"))
        .child(nav_item(s, k, "专题", &ICON_TOPIC, Page::Topics, current, Some(s.topics.len())))
        .child(nav_item(s, k, "待办 / 收藏", &ICON_TODO, Page::Todo, current, Some(todos)))
        .child(nav_item(s, k, "已读", &ICON_FEED, Page::Done, current, None))
        .child(nav_item(s, k, "观点", &ICON_TOPIC, Page::Opinions, current, Some(s.people.people.len())))
        .child(nav_item(
            s,
            k,
            "创作",
            &ICON_TODO,
            Page::Creator,
            current,
            Some(
                s.creator
                    .tasks
                    .iter()
                    .filter(|t| crate::creator::task_is_active(&t.status))
                    .count(),
            ),
        ))
        .child(nav_item(s, k, "设置", &ICON_SETTINGS, Page::Settings, current, None))
        .child(el().grow(1.0))
        .child(
            col()
                .gap(8.0)
                .px(4.0)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(status_dot(s, k))
                        .child(
                            text(link_label(s))
                                .font(meta_style())
                                .color(k.c.text_weak)
                                .shrink()
                                .truncate(),
                        ),
                )
                .child(
                    text(if s.username_label.is_empty() {
                        "未登录".to_string()
                    } else {
                        s.username_label.clone()
                    })
                    .font(meta_style())
                    .color(k.c.text_muted),
                )
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(
                            Button::new("快捷键")
                                .variant(ButtonVariant::Ghost)
                                .control_size(ControlSize::Small)
                                .leading(icon(&glyphs::KEYBOARD, 14.0).color(k.c.icon_muted))
                                .on_press(|s: &mut AppState| s.shortcuts_open = !s.shortcuts_open)
                                .build(k),
                        )
                        .child(keycap("?", k)),
                ),
        )
}

fn kind_nav(s: &AppState, k: &Kit, label: &'static str, kind: &'static str) -> El {
    let count = s
        .items
        .iter()
        .filter(|it| crate::labels::kind_matches(&it.kind, kind))
        .filter(|it| !s.hide_read || !s.read.get(&it.id).map(|r| r.read).unwrap_or(false))
        .count();
    let active = s.page == Page::Feed && s.kind == kind;
    row()
        .key(format!("nav-kind-{kind}"))
        .w_full()
        .gap(10.0)
        .items_center()
        .px(10.0)
        .py(7.0)
        .radius(10.0)
        .fill(if active { k.alpha(k.c.text_accent, if s.dark { 0.18 } else { 0.12 }) } else { Color::TRANSPARENT })
        .hover_fill(k.c.hover)
        .on_press(move |s: &mut AppState| {
            s.page = Page::Feed;
            s.kind = kind.into();
        })
        .child(text(label).font(meta_style()).color(if active { k.c.text_strong } else { k.c.text_weak }).grow(1.0))
        .child(text(count.to_string()).font(meta_style()).color(k.c.text_muted))
}

fn done_view(s: &AppState, k: &Kit) -> El {
    let mut list = col().w_full().gap(8.0).padding(24.0);
    let mut any = false;
    for item in &s.items {
        if s.read.get(&item.id).map(|r| r.read).unwrap_or(false) {
            any = true;
            let id = item.id.clone();
            list = list.child(
                col()
                    .w_full()
                    .gap(4.0)
                    .padding(12.0)
                    .radius(12.0)
                    .fill(card_fill(s, k))
                    .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &id, tx))
                    .child(text(item.title.clone()).font(title_style()).color(k.c.text_strong).wrap())
                    .child(text(format!("{} · {}", crate::labels::source_label(&item.source), item.date)).font(meta_style()).color(k.c.text_muted)),
            );
        }
    }
    if !any {
        list = list.child(text("还没有已读文章。").font(body_style()).color(k.c.text_weak));
    }
    col().w_full().grow(1.0).min_h(0.0).child(col().key("done-scroll").grow(1.0).scroll(ScrollSpec::default()).child(list))
}

fn opinions_view(s: &AppState, k: &Kit) -> El {
    if s.people.people.is_empty() && s.people.items.is_empty() {
        return col()
            .w_full()
            .grow(1.0)
            .padding(24.0)
            .child(text("观点").font(reader_title_style()).color(k.c.text_strong))
            .child(text("还没有缓存观点数据。同步后会拉取 /people.json，离线也能查看作者与观点。").font(body_style()).color(k.c.text_weak).wrap());
    }
    let mut chips = row().gap(6.0).items_center().flex_wrap();
    let all_active = s.people_topic.is_empty();
    chips = chips.child(
        Button::new("全部话题")
            .variant(if all_active { ButtonVariant::Neutral } else { ButtonVariant::Ghost })
            .control_size(ControlSize::Small)
            .on_press(|s: &mut AppState| {
                s.people_topic.clear();
            })
            .build(k),
    );
    for topic in &s.people.topics {
        let key = topic.key.clone();
        let active = s.people_topic == topic.key;
        let label = if topic.emoji.is_empty() {
            topic.label.clone()
        } else {
            format!("{} {}", topic.emoji, topic.label)
        };
        chips = chips.child(
            Button::new(label)
                .variant(if active { ButtonVariant::Neutral } else { ButtonVariant::Ghost })
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| {
                    s.people_topic = key.clone();
                })
                .build(k),
        );
    }
    let mut author_chips = row().gap(6.0).items_center().flex_wrap();
    for person in &s.people.people {
        let pid = person.id.clone();
        let active = s.people_person == person.id;
        author_chips = author_chips.child(
            Button::new(person.name.clone())
                .variant(if active { ButtonVariant::Neutral } else { ButtonVariant::Ghost })
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| {
                    if s.people_person == pid {
                        s.people_person.clear();
                    } else {
                        s.people_person = pid.clone();
                    }
                })
                .build(k),
        );
    }
    let mut authors = col().w_full().gap(8.0);
    authors = authors.child(text("作者").font(title_style()).color(k.c.text_strong));
    for person in &s.people.people {
        if !s.people_topic.is_empty()
            && !person.views.contains_key(&s.people_topic)
            && !s.people.items.iter().any(|it| it.person == person.id && it.topics.iter().any(|t| t == &s.people_topic))
        {
            continue;
        }
        let pid = person.id.clone();
        let selected = s.people_person == person.id;
        let view_line = if s.people_topic.is_empty() {
            person.summary.clone()
        } else {
            person
                .views
                .get(&s.people_topic)
                .cloned()
                .unwrap_or_else(|| person.summary.clone())
        };
        authors = authors.child(
            col()
                .w_full()
                .gap(6.0)
                .padding(10.0)
                .radius(12.0)
                .fill(if selected { k.alpha(k.c.text_accent, 0.10) } else { card_fill(s, k) })
                .border(1.0, hairline(s, k))
                .on_press(move |s: &mut AppState| {
                    if s.people_person == pid {
                        s.people_person.clear();
                    } else {
                        s.people_person = pid.clone();
                    }
                })
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(text(person.name.clone()).font(title_style()).color(k.c.text_strong))
                        .child(text(person.zh.clone()).font(meta_style()).color(k.c.text_muted))
                        .child(el().grow(1.0))
                        .child(meta_pill(&format!("{} 条", person.n), k, s))
                        .child(text(person.latest.clone()).font(meta_style()).color(k.c.text_muted)),
                )
                .child(text(person.bio.clone()).font(meta_style()).color(k.c.text_weak).wrap())
                .child(text(view_line).font(body_style()).color(k.c.text_strong).wrap().max_lines(2)),
        );
    }
    let mut views = col().w_full().gap(8.0);
    if let Some(person) = s.people.person(&s.people_person) {
        let mut summary = col()
            .w_full()
            .gap(6.0)
            .padding(14.0)
            .radius(12.0)
            .fill(card_fill(s, k))
            .border(1.0, hairline(s, k))
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(text(person.name.clone()).font(title_style()).color(k.c.text_strong))
                    .child(text(person.zh.clone()).font(meta_style()).color(k.c.text_muted))
                    .child(el().grow(1.0))
                    .child(meta_pill(&format!("{} 条", person.n), k, s)),
            )
            .child(text(person.bio.clone()).font(meta_style()).color(k.c.text_weak).wrap())
            .child(text(person.summary.clone()).font(body_style()).color(k.c.text_strong).wrap());
        let view_text = if s.people_topic.is_empty() {
            person.views.values().cloned().collect::<Vec<_>>().join(" ")
        } else {
            person.views.get(&s.people_topic).cloned().unwrap_or_default()
        };
        if !view_text.is_empty() {
            summary = summary.child(text(view_text).font(body_style()).color(k.c.text_weak).wrap().max_lines(3));
        }
        views = views.child(summary);
    }
    views = views.child(text("观点列表").font(title_style()).color(k.c.text_strong));
    for item in s.people.filtered_items(&s.people_topic, &s.people_person) {
        let press_url = item.url.clone();
        views = views.child(
            col()
                .w_full()
                .gap(4.0)
                .padding(12.0)
                .radius(12.0)
                .fill(card_fill(s, k))
                .border(1.0, hairline(s, k))
                .on_press({
                    let item_id = item.id.clone();
                    let feed = crate::people::feed_id(item);
                    move |s: &mut AppState, tx: &mut Tx| {
                        open_people_item(s, &item_id, &feed, &press_url, tx);
                    }
                })
                .child(
                    text(item.title.clone())
                    .font(title_style())
                    .color(k.c.text_strong)
                    .wrap(),
                )
                .child(
                    text(format!(
                        "{} · {} · {}",
                        s.people.person(&item.person).map(|p| p.name.as_str()).unwrap_or(&item.person),
                        item.kind,
                        item.date
                    ))
                    .font(meta_style())
                    .color(k.c.text_muted),
                )
                .child(text(item.gist.clone()).font(body_style()).color(k.c.text_weak).wrap().max_lines(2))
                .child({
                    let url = item.url.clone();
                    if url.is_empty() {
                        el().h(0.0)
                    } else {
                        Button::new("原文 ↗")
                            .variant(ButtonVariant::Ghost)
                            .control_size(ControlSize::Small)
                            .on_press(move |s: &mut AppState| request_open_external(s, &url, "观点原文"))
                            .build(k)
                    }
                }),
        );
    }
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            col()
                .key("people-scroll")
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(
                    col()
                        .w_full()
                        .gap(14.0)
                        .padding(24.0)
                        .child(text("观点").font(reader_title_style()).color(k.c.text_strong))
                        .child(chips)
                        .child(author_chips)
                        .child(views)
                        .child(authors),
                ),
        )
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
        Link::Online => "已同步".into(),
        Link::Offline => "离线缓存".into(),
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

fn nav_item(
    s: &AppState,
    k: &Kit,
    label: &'static str,
    glyph: &'static Icon,
    page: Page,
    current: Page,
    count: Option<usize>,
) -> El {
    let active = page == current;
    let ink = if active { k.c.text_strong } else { k.c.text_weak };
    let mut item = row()
        .key(format!("nav-{}", label))
        .w_full()
        .gap(10.0)
        .items_center()
        .px(10.0)
        .py(8.0)
        .radius(10.0)
        .fill(if active { k.alpha(k.c.text_accent, if s.dark { 0.18 } else { 0.12 }) } else { Color::TRANSPARENT })
        .hover_fill(k.c.hover)
        .focusable(true)
        .focus_ring(2.0, 1.0, k.c.border_focus)
        .on_press(move |s: &mut AppState| {
            if s.page == Page::Reader {
                persist_progress(s);
            }
            s.page = page;
            if page == Page::Feed {
                s.kind.clear();
            }
            if page == Page::Creator {
                refresh_creator(s);
                cache_creator_images(s);
            }
            s.shortcuts_open = false;
        })
        .child(icon(glyph, 16.0).color(if active { k.c.text_accent } else { k.c.icon_muted }))
        .child(text(label).font(TextStyle::new(13.0, if active { 620.0 } else { 500.0 }).lh(18.0)).color(ink).grow(1.0));
    if let Some(n) = count.filter(|n| *n > 0) {
        item = item.child(
            el()
                .px(6.0)
                .py(1.0)
                .radius(8.0)
                .fill(if active { k.c.bg_accent } else { k.c.layer_02 })
                .child(
                    text(n.to_string())
                        .font(TextStyle::new(11.0, 600.0).lh(14.0))
                        .color(if active { k.c.submit_fg } else { k.c.text_muted }),
                ),
        );
    }
    item
}

fn header(s: &AppState, k: &Kit) -> El {
    let (label, tone) = match s.link {
        Link::Online => ("在线", k.c.success.fg),
        Link::Offline => ("离线", k.c.warning.fg),
        Link::Syncing => ("同步中", k.c.text_accent),
    };
    col()
        .w_full()
        .child(
            row()
                .w_full()
                .items_center()
                .gap(12.0)
                .px(24.0)
                .py(14.0)
                .child(text(page_title(s)).font(TextStyle::new(18.0, 650.0).lh(24.0)).color(k.c.text_strong))
                .child(text(label).font(meta_style()).color(tone))
                .child(
                    text(s.status.clone())
                        .font(meta_style())
                        .color(k.c.text_muted)
                        .shrink()
                        .truncate(),
                )
                .child(el().grow(1.0))
                .child(
                    Button::new(if s.dark { "浅色" } else { "深色" })
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .shortcut("D")
                        .on_press(|s: &mut AppState, tx: &mut Tx| toggle_theme(s, tx))
                        .build(k),
                )
                .child(
                    Button::new("同步")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .shortcut("R")
                        .on_press(|s: &mut AppState| start_sync(s, true))
                        .build(k),
                )
                .child(
                    Button::new("同步阅读版")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| start_reader_sync(s))
                        .build(k),
                ),
        )
        .child(if s.link == Link::Offline {
            row()
                .w_full()
                .px(24.0)
                .py(8.0)
                .fill(k.c.warning.bg)
                .child(
                    text("当前离线。正在显示本地缓存，恢复网络后会自动同步。")
                        .font(meta_style())
                        .color(k.c.warning.fg)
                        .wrap(),
                )
        } else {
            el().h(0.0)
        })
}

fn page_title(s: &AppState) -> &'static str {
    match s.page {
        Page::Feed | Page::Login => "推荐",
        Page::Reader => "阅读",
        Page::Topics | Page::Topic => "专题",
        Page::Todo => "待办",
        Page::Done => "已读",
        Page::Opinions => "观点",
        Page::Creator => "创作",
        Page::Settings => "设置",
    }
}

fn page_body(s: &AppState, k: &Kit) -> El {
    match s.page {
        Page::Feed | Page::Login => feed_view(s, k),
        Page::Reader => reader_view(s, k),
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
    col()
        .w_full()
        .h_full()
        .center()
        .fill(k.c.page)
        .child(
            col()
                .w(420.0)
                .gap(14.0)
                .padding(28.0)
                .radius(18.0)
                .fill(card_fill(s, k))
                .border(1.0, hairline(s, k))
                .shadow(10.0, 28.0, k.alpha(k.c.black, if s.dark { 0.35 } else { 0.08 }))
                .child(
                    row()
                        .gap(10.0)
                        .items_center()
                        .child(app_icon_el(s))
                        .child(text("每日推荐").font(TextStyle::new(20.0, 650.0).lh(26.0)).color(k.c.text_strong)),
                )
                .child(
                    text("登录后同步你的推荐。已缓存的文章可以离线阅读。")
                        .font(body_style())
                        .color(k.c.text_weak)
                        .wrap(),
                )
                .child(text("用户名").font(meta_style()).color(k.c.text_strong))
                .child(
                    TextInput::new(&s.username)
                        .label("用户名")
                        .placeholder("用户名")
                        .width(None)
                        .on_edit(|s: &mut AppState| &mut s.username)
                        .build(k),
                )
                .child(text("口令").font(meta_style()).color(k.c.text_strong))
                .child(
                    TextInput::new(&s.password)
                        .label("口令")
                        .placeholder("password")
                        .secure()
                        .width(None)
                        .on_edit(|s: &mut AppState| &mut s.password)
                        .on_submit(|s: &mut AppState, _| start_login(s))
                        .build(k),
                )
                .child(
                    text(if s.login_error.is_empty() {
                        s.server.clone()
                    } else {
                        s.login_error.clone()
                    })
                    .font(meta_style())
                    .color(if s.login_error.is_empty() {
                        k.c.text_muted
                    } else {
                        k.c.danger.fg
                    })
                    .wrap(),
                )
                .child(
                    Button::new("登录")
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut AppState| start_login(s))
                        .build(k),
                ),
        )
}

fn feed_view(s: &AppState, k: &Kit) -> El {
    let ids = visible_ids(s);
    let count = ids.len();
    let filters = SegmentedControl::new(&["全部", "未读", "书签"], Some(match s.filter {
        Filter::All => 0,
        Filter::Unread => 1,
        Filter::Bookmarked => 2,
    }))
    .key("feed-filter")
    .on_pick(|s: &mut AppState, i, _| {
        s.filter = match i {
            1 => Filter::Unread,
            2 => Filter::Bookmarked,
            _ => Filter::All,
        };
        ensure_selection(s);
    })
    .build(k);

    let sources = source_labels_for(s);
    let mut source_labels = vec!["全部来源".to_string()];
    source_labels.extend(sources.iter().map(|(_key, label, n)| format!("{label} {n}")));
    let source_keys: Vec<String> = sources.iter().map(|(key, _, _)| key.clone()).collect();
    let source_idx = if s.source.is_empty() {
        0
    } else {
        source_keys.iter().position(|x| x == &s.source).map(|i| i + 1).unwrap_or(0)
    };

    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            col()
                .w_full()
                .gap(10.0)
                .px(24.0)
                .pt(4.0)
                .pb(12.0)
                .child(
                    row()
                        .w_full()
                        .gap(12.0)
                        .items_center()
                        .child(filters)
                        .child(
                            Button::new(if s.deep_only { "已深挖 · 开" } else { "已深挖" })
                                .variant(if s.deep_only { ButtonVariant::Contrast } else { ButtonVariant::Neutral })
                                .control_size(ControlSize::Small)
                                .on_press(|s: &mut AppState| s.deep_only = !s.deep_only)
                                .build(k),
                        )
                        .child(
                            Button::new(if s.hide_read { "显示已读" } else { "隐藏已读" })
                                .variant(ButtonVariant::Neutral)
                                .control_size(ControlSize::Small)
                                .on_press(|s: &mut AppState| {
                                    s.hide_read = !s.hide_read;
                                    s.filter = if s.hide_read { Filter::Unread } else { Filter::All };
                                    if !s.demo {
                                        if let Ok(db) = Db::open(&s.home) {
                                            let _ = db.set_meta("hide_read", if s.hide_read { "1" } else { "0" });
                                        }
                                    }
                                    ensure_selection(s);
                                })
                                .build(k),
                        )
                        .child(
                            el().key("feed-search").grow(1.0).max_w(360.0).child(
                                TextInput::new(&s.search)
                                    .label("搜索")
                                    .placeholder("搜索标题、摘要和正文")
                                    .leading_icon(&glyphs::SEARCH)
                                    .trailing(keycap("/", k))
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.search)
                                    .build(k),
                            ),
                        )
                        .child(el().grow(1.0))
                        .child(
                            text(format!("{count} 篇"))
                                .font(meta_style())
                                .color(k.c.text_muted),
                        ),
                )
                .child(filter_chips(s, k, &source_labels, &source_keys, source_idx)),
        )
        .child(
            col()
                .key("feed-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(
                    col()
                        .key("feed-rows")
                        .w_full()
                        .growth(GrowthSpec::default())
                        .virtual_rows(
                            feed_entries(s).len(),
                            248.0,
                            |s: &AppState, i| {
                                feed_entries(s)
                                    .get(i)
                                    .map(|e| e.key())
                                    .unwrap_or_else(|| format!("row-{i}"))
                                    .into()
                            },
                            |s: &AppState, i| feed_entry_row(s, i),
                        ),
                ),
        )
}

fn source_labels_for(s: &AppState) -> Vec<(String, String, usize)> {
    let mut sources: Vec<(String, String, usize)> = Vec::new();
    for it in &s.items {
        if it.source.is_empty() {
            continue;
        }
        if let Some(slot) = sources.iter_mut().find(|(k, _, _)| k == &it.source) {
            slot.2 += 1;
        } else {
            sources.push((it.source.clone(), crate::labels::source_label(&it.source), 1));
        }
    }
    sources.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.cmp(&b.1)));
    sources
}

fn filter_chips(
    _s: &AppState,
    k: &Kit,
    sources: &[String],
    source_keys: &[String],
    source_idx: usize,
) -> El {
    let source_keys = source_keys.to_vec();
    let mut row_el = row().gap(6.0).items_center().flex_wrap();
    for (i, label) in sources.iter().enumerate() {
        let active = i == source_idx;
        let source_keys = source_keys.clone();
        row_el = row_el.child(
            Button::new(label.clone())
                .variant(if active {
                    ButtonVariant::Neutral
                } else {
                    ButtonVariant::Ghost
                })
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| {
                    s.source = if i == 0 {
                        String::new()
                    } else {
                        source_keys.get(i - 1).cloned().unwrap_or_default()
                    };
                    s.category.clear();
                    ensure_selection(s);
                })
                .build(k),
        );
    }
    row_el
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
    s.items.iter().find(|it| it.id == id)
}

fn feed_entries(s: &AppState) -> Vec<FeedEntry> {
    let ids = visible_ids(s);
    let by_id: HashMap<&str, &Item> = s.items.iter().map(|it| (it.id.as_str(), it)).collect();
    let mut topic_members: HashMap<String, Vec<String>> = HashMap::new();
    for id in &ids {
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
        out.push(FeedEntry::Item(id));
    }
    out
}

fn feed_entry_row(s: &AppState, index: usize) -> El {
    match feed_entries(s).get(index) {
        Some(FeedEntry::Item(id)) => feed_row_item(s, id),
        Some(FeedEntry::Topic { id, items }) => topic_feed_card(s, id, items),
        None => el().h(1.0),
    }
}

fn topic_feed_card(s: &AppState, topic_id: &str, items: &[String]) -> El {
    let k = kit_of(s);
    let topic = s.topics.iter().find(|t| t.id == topic_id);
    let title = topic.map(|t| t.title.clone()).unwrap_or_else(|| "专题".into());
    let narrative = topic.map(|t| t.narrative.clone()).unwrap_or_default();
    let open_id = topic_id.to_string();
    let mut inner = col()
        .w_full()
        .gap(8.0)
        .padding(14.0)
        .radius(14.0)
        .fill(card_fill(s, &k))
        .border(1.0, hairline(s, &k))
        .child(
            col()
                .w_full()
                .gap(8.0)
                .on_press(move |s: &mut AppState| {
                    s.open_topic = open_id.clone();
                    s.page = Page::Topic;
                })
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(meta_pill("专题", &k, s))
                        .child(text(title).font(title_style()).color(k.c.text_strong).wrap().grow(1.0))
                        .child(meta_pill(&format!("{} 篇", items.len()), &k, s)),
                )
                .child(text(narrative).font(body_style()).color(k.c.text_weak).wrap().max_lines(3)),
        )
        .child(el().w_full().h(1.0).fill(hairline(s, &k)));
    for id in items.iter().take(3) {
        if let Some(item) = s.items.iter().find(|it| &it.id == id) {
            let open_id = item.id.clone();
            inner = inner.child(
                text(item.title.clone())
                    .font(meta_style())
                    .color(k.c.text_accent)
                    .wrap()
                    .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &open_id, tx)),
            );
        }
    }
    col()
        .key(format!("feed-topic-{topic_id}"))
        .w_full()
        .px(24.0)
        .py(6.0)
        .child(inner)
}

fn item_dd(it: &Item) -> i64 {
    serde_json::from_str::<serde_json::Value>(&it.raw)
        .ok()
        .and_then(|v| v.get("dd").and_then(|x| x.as_i64().or_else(|| x.as_u64().map(|n| n as i64))))
        .unwrap_or(0)
}

fn visible_ids(s: &AppState) -> Vec<String> {
    let q = s.search.text.trim().to_lowercase();
    let bookmarked: HashSet<String> = s
        .todos
        .iter()
        .filter(|t| !t.deleted)
        .map(|t| {
            if t.feed_id.is_empty() {
                t.id.clone()
            } else {
                t.feed_id.clone()
            }
        })
        .collect();
    let search_hits: Option<HashSet<String>> = if q.is_empty() {
        None
    } else if s.demo {
        None
    } else {
        Db::open(&s.home)
            .ok()
            .and_then(|db| db.search_ids(&q).ok())
            .map(|ids| ids.into_iter().collect())
    };
    s.items
        .iter()
        .filter(|it| {
            if !s.source.is_empty() && it.source != s.source {
                return false;
            }
            if !s.category.is_empty() && it.category != s.category {
                return false;
            }
            if !crate::labels::kind_matches(&it.kind, &s.kind) {
                return false;
            }
            let read = s.read.get(&it.id).map(|r| r.read).unwrap_or(false);
            if q.is_empty() {
                match s.filter {
                    Filter::Unread if read => return false,
                    Filter::Bookmarked if !bookmarked.contains(&it.id) => return false,
                    _ => {}
                }
                if s.hide_read && read && s.filter != Filter::Bookmarked {
                    return false;
                }
                if s.deep_only && item_dd(it) <= 0 {
                    return false;
                }
                return true;
            }
            match s.filter {
                Filter::Bookmarked if !bookmarked.contains(&it.id) => return false,
                _ => {}
            }
            if s.deep_only && item_dd(it) <= 0 {
                return false;
            }
            if let Some(hits) = &search_hits {
                return hits.contains(&it.id);
            }
            let mut blob = it.search_blob_with_label(&crate::labels::source_label(&it.source));
            blob.push(' ');
            blob.push_str(&it.source.to_lowercase());
            for ((id, _), body) in &s.docs {
                if id == &it.id {
                    blob.push(' ');
                    blob.push_str(&body.to_lowercase());
                }
            }
            q.split_whitespace().all(|term| blob.contains(term))
        })
        .map(|it| it.id.clone())
        .collect()
}

fn ensure_selection(s: &mut AppState) {
    let ids = visible_ids(s);
    if ids.iter().any(|id| id == &s.selected_id) {
        return;
    }
    s.selected_id = ids.first().cloned().unwrap_or_default();
}

fn feed_row_item(s: &AppState, id: &str) -> El {
    let k = kit_of(s);
    let Some(item) = item_by_id(s, id) else {
        return el().h(1.0);
    };
    let read = s.read.get(&item.id).map(|r| r.read).unwrap_or(false);
    let bookmarked = s.todos.iter().any(|t| !t.deleted && (t.id == item.id || t.feed_id == item.id));
    let selected = s.selected_id == item.id;
    let open_id = item.id.clone();
    let select_id = item.id.clone();
    let poster = poster_el(s, item, &k, 132.0, 88.0);
    row()
        .key(format!("feed-{}", item.id))
        .w_full()
        .px(24.0)
        .py(6.0)
        .child(
            row()
                .w_full()
                .gap(16.0)
                .padding(12.0)
                .radius(14.0)
                .fill(if selected {
                    k.alpha(k.c.text_accent, if s.dark { 0.14 } else { 0.08 })
                } else {
                    card_fill(s, &k)
                })
                .border(1.0, if selected { k.c.border_focus } else { hairline(s, &k) })
                .shadow(1.0, 8.0, k.alpha(k.c.black, if s.dark { 0.28 } else { 0.05 }))
                .hover_fill(k.c.hover)
                .hover_border(if selected { k.c.border_focus } else { k.c.border_strong })
                .focusable(true)
                .focus_ring(2.0, 2.0, k.c.border_focus)
                .focus_ring_radius(14.0)
                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                    s.selected_id = select_id.clone();
                    open_article(s, &open_id, tx);
                })
                .child(poster)
                .child(
                    col()
                        .grow(1.0)
                        .min_h(0.0)
                        .gap(6.0)
                        .child(
                            row()
                                .gap(8.0)
                                .items_center()
                                .child(if read {
                                    el().w(0.0)
                                } else {
                                    el().size(7.0, 7.0).radius(4.0).fill(k.c.text_accent)
                                })
                                .child(
                                    text(item.title.clone())
                                        .font(title_style())
                                        .color(if read { k.c.text_weak } else { k.c.text_strong })
                                        .wrap()
                                        .max_lines(3),
                                ),
                        )
                        .child(
                            row()
                                .gap(6.0)
                                .items_center()
                                .child(meta_pill(&crate::labels::source_label(&item.source), &k, s))
                                .child(if crate::labels::source_label(&item.source) == crate::labels::kind_label(&item.kind)
                                    || crate::labels::source_label(&item.source) == item.category
                                {
                                    el().w(0.0)
                                } else {
                                    meta_pill(crate::labels::kind_label(&item.kind), &k, s)
                                })
                                .child(if item.rt > 0 {
                                    meta_pill(&format!("约 {} 分钟", item.rt), &k, s)
                                } else {
                                    el().w(0.0)
                                })
                                .child(if item.hn_points > 0 || item.hn_comments > 0 {
                                    meta_pill(&format!("▲ {} · 💬 {}", item.hn_points, item.hn_comments), &k, s)
                                } else {
                                    el().w(0.0)
                                })
                                .child(if let Some(topic) = item.topic_ids.first() {
                                    meta_pill(topic, &k, s)
                                } else {
                                    el().w(0.0)
                                })
                                .child(text(item.date.clone()).font(meta_style()).color(k.c.text_muted))
                                .child(if bookmarked {
                                    meta_pill("书签", &k, s)
                                } else {
                                    el().w(0.0)
                                })
                                .child(if item.comment_count() > 0 {
                                    meta_pill(&format!("评论精选 {}", item.comment_count()), &k, s)
                                } else {
                                    el().w(0.0)
                                })
                                .child(if read {
                                    text("已读").font(meta_style()).color(k.c.text_muted)
                                } else {
                                    text("未读").font(meta_style()).color(k.c.text_accent)
                                }),
                        )
                        .child(media_card_line(item, s, &k))
                        .child(
                            text(item.takeaway.clone())
                                .font(body_style())
                                .color(if read { k.c.text_muted } else { k.c.text_weak })
                                .wrap()
                                .max_lines(2),
                        )
                        .child(if let Some(gist) = item.comments.as_ref().map(|c| c.gist.clone()).filter(|g| !g.is_empty()) {
                            text(format!("精选评论 · {}  {}", item.comment_count(), gist))
                                .font(meta_style())
                                .color(k.c.text_muted)
                                .wrap()
                                .max_lines(2)
                        } else {
                            el().h(0.0)
                        })
                        .child(
                            row()
                                .gap(6.0)
                                .child(
                                    Button::new(if read { "标为未读" } else { "标为已读" })
                                        .variant(ButtonVariant::Ghost)
                                        .control_size(ControlSize::Small)
                                        .on_press({
                                            let id = item.id.clone();
                                            move |s: &mut AppState| {
                                                let read = s.read.get(&id).map(|r| r.read).unwrap_or(false);
                                                set_read_local(s, &id, !read, "manual");
                                            }
                                        })
                                        .build(&k),
                                )
                                .child(
                                    Button::new(if bookmarked { "取消收藏" } else { "收藏" })
                                        .variant(ButtonVariant::Ghost)
                                        .control_size(ControlSize::Small)
                                        .on_press({
                                            let id = item.id.clone();
                                            move |s: &mut AppState| toggle_bookmark_id(s, &id)
                                        })
                                        .build(&k),
                                )
                                .child(
                                    Button::new("原文 ↗")
                                        .variant(ButtonVariant::Ghost)
                                        .control_size(ControlSize::Small)
                                        .on_press({
                                            let url = item.url.clone();
                                            move |s: &mut AppState| request_open_external(s, &url, "原文")
                                        })
                                        .build(&k),
                                )
                                .child(
                                    Button::new("复制链接")
                                        .variant(ButtonVariant::Ghost)
                                        .control_size(ControlSize::Small)
                                        .on_press({
                                            let url = item.url.clone();
                                            move |s: &mut AppState| copy_article_url(s, &url)
                                        })
                                        .build(&k),
                                ),
                        ),
                ),
        )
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
                    bits.push(format!("看到 {} 秒", rec.t));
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
        item.media_path()
            .map(|p| absolute_url(&s.server, p))
            .unwrap_or_default()
    };
    if let Some(img) = s.images.get(&key) {
        el()
            .size(w, h)
            .radius(10.0)
            .clip_rounded(10.0)
            .pixels_fit(img.pixels(), SurfaceFit::Fill)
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

fn reader_tab_keys(s: &AppState) -> Vec<String> {
    let mut keys = Vec::new();
    if let Some(item) = s.items.iter().find(|it| it.id == s.open_id) {
        for tab in &item.read_tabs {
            let canon = crate::model::canon_tab(tab);
            if !keys.iter().any(|k| k == &canon) {
                keys.push(canon);
            }
        }
    }
    for tab in ["sum", "full", "web", "zh"] {
        if s.docs.contains_key(&(s.open_id.clone(), tab.into())) && !keys.iter().any(|k| k == tab) {
            keys.push(tab.into());
        }
    }
    if keys.is_empty() {
        if s.docs.contains_key(&(s.open_id.clone(), "中文摘要".into())) {
            keys.push("sum".into());
        }
        if s.docs.contains_key(&(s.open_id.clone(), "原文·译文".into())) {
            keys.push("full".into());
        }
    }
    keys
}

fn reader_tab_labels(keys: &[String]) -> Vec<&'static str> {
    keys.iter()
        .map(|k| if k == "zh" { "中文译文" } else { crate::model::tab_label(k) })
        .collect()
}

fn reader_surface(s: &AppState, k: &Kit) -> Color {
    match s.reader_theme.as_str() {
        "sepia" => rune::hex("#f4ecd8").unwrap_or(k.c.page),
        "dark" => rune::hex("#14161a").unwrap_or(k.c.page),
        "light" => rune::hex("#ffffff").unwrap_or(k.c.page),
        _ => rune::hex("#faf8f4").unwrap_or(k.c.page),
    }
}

fn reader_view(s: &AppState, k: &Kit) -> El {
    let item = s.items.iter().find(|it| it.id == s.open_id);
    let people_item = s.people.items.iter().find(|it| it.id == s.open_id);
    let title = item
        .map(|it| it.title.clone())
        .or_else(|| people_item.map(|it| it.title.clone()))
        .unwrap_or_else(|| "文章".into());
    let tab_keys = reader_tab_keys(s);
    let tab_key = tab_keys
        .get(s.reader_tab)
        .cloned()
        .or_else(|| tab_keys.first().cloned())
        .unwrap_or_else(|| "sum".into());
    let body = s
        .docs
        .get(&(s.open_id.clone(), tab_key.clone()))
        .cloned()
        .or_else(|| {
            let label = crate::model::tab_label(&tab_key);
            s.docs.get(&(s.open_id.clone(), label.into())).cloned()
        })
        .unwrap_or_default();
    let no_reader = item.map(|it| !it.has_reader() && tab_keys.is_empty()).unwrap_or(false);
    let show_title = true;
    let _ = body_starts_with_title;
    let url = item
        .map(|it| it.url.clone())
        .or_else(|| people_item.map(|it| it.url.clone()))
        .unwrap_or_default();
    let source = item.map(|it| it.source.clone()).unwrap_or_default();
    let date = item.map(|it| it.date.clone()).unwrap_or_default();
    let category = item.map(|it| it.category.clone()).unwrap_or_default();
    let read = s.read.get(&s.open_id).map(|r| r.read).unwrap_or(false);
    let bookmarked = s
        .todos
        .iter()
        .any(|t| !t.deleted && (t.id == s.open_id || t.feed_id == s.open_id));
    let progress = if s.scroll_d > 1.0 {
        (s.scroll_y / s.scroll_d).clamp(0.0, 1.0)
    } else {
        0.0
    };
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(reader_surface(s, k))
        .child(
            row()
                .w_full()
                .h(2.0)
                .child(el().grow(progress.max(0.001)).h(2.0).fill(k.c.text_accent))
                .child(el().grow((1.0 - progress).max(0.001)).h(2.0).fill(k.alpha(k.c.text_strong, 0.08))),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .px(24.0)
                .py(8.0)
                .child(
                    Button::new("返回")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .shortcut("Esc")
                        .on_press(|s: &mut AppState| {
                            persist_progress(s);
                            s.page = if s.reader_from_people { Page::Opinions } else { Page::Feed };
                            s.reader_from_people = false;
                        })
                        .build(k),
                )
                .child(
                    {
                        let labels = reader_tab_labels(&tab_keys);
                        if labels.is_empty() {
                            el().w(0.0)
                        } else {
                            SegmentedControl::new(&labels, Some(s.reader_tab.min(labels.len().saturating_sub(1))))
                                .key("reader-tabs")
                                .width(Some(280.0))
                                .on_pick(|s: &mut AppState, i, _| s.reader_tab = i)
                                .build(k)
                        }
                    },
                )
                .child(el().grow(1.0))
                .child(
                    Button::new(if read { "标为未读" } else { "标为已读" })
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .shortcut("M")
                        .on_press(|s: &mut AppState| toggle_read(s))
                        .build(k),
                )
                .child(
                    Button::new(if bookmarked { "取消书签" } else { "加入书签" })
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .shortcut("B")
                        .on_press(|s: &mut AppState| toggle_bookmark(s))
                        .build(k),
                )
                .child(
                    Button::new("✎ 创作")
                        .variant(ButtonVariant::Neutral)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| open_item_composer(s))
                        .build(k),
                )
                .child(
                    Button::new("译成中文")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut AppState| translate_open_article(s))
                        .build(k),
                )
                .child(
                    Button::new("原网页 ↗")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .shortcut("V")
                        .on_press({
                            let url = url.clone();
                            move |s: &mut AppState| request_open_external(s, &url, "原网页")
                        })
                        .build(k),
                )
                .child(
                    Button::new("复制链接")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .shortcut("C")
                        .on_press({
                            let url = url.clone();
                            move |s: &mut AppState| copy_article_url(s, &url)
                        })
                        .build(k),
                ),
        )
        .child(reader_toolbar(s, k))
        .child(toc_panel(s, k, &body))
        .child(
            col()
                .key("reader-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .on_scroll_offset_state(|s: &mut AppState, pos: ScrollPos, tx: &mut Tx| {
                    if let Some(y) = s.restore_y.take() {
                        tx.scroll_to_y("reader-scroll", y);
                    }
                    s.scroll_y = pos.offset[1];
                    s.scroll_d = pos.max[1].max(pos.drawn[1]);
                })
                .child(
                    col()
                        .w_full()
                        .items_center()
                        .child(
                            col()
                                .w_full()
                                .max_w(760.0)
                                .gap(14.0)
                                .px(28.0)
                                .py(12.0)
                                .child(reader_header_pills(s, k, item, &source, &category, &date))
                                .child(if show_title {
                                    text(title)
                                        .font(reader_title_style())
                                        .color(k.c.text_strong)
                                        .wrap()
                                } else {
                                    el().h(0.0)
                                })
                                .child(reader_meta_line(s, k, item))
                                .child(media_reader_panel(s, k, item))
                                .child(comments_block(s, k, item))
                                .child(if no_reader || body.trim().is_empty() {
                                    no_reader_card(s, k, item)
                                } else {
                                    reader_body(s, k, &body, &tab_key)
                                })
                                .child(reader_footer(s, k, item))
                                .child(el().h(32.0)),
                        ),
                ),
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
                        s.open_topic = open.clone();
                        s.page = Page::Topic;
                    })
                    .child(text(format!("同一专题 · {}", topic.title)).font(title_style()).color(k.c.text_strong).wrap())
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
                    .color(k.c.text_accent)
                    .wrap()
                    .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &id, tx)),
            );
        }
    }
    let ids = visible_ids(s);
    if let Some(pos) = ids.iter().position(|id| id == &item.id) {
        let prev_ids = ids.clone();
        let next_ids = ids.clone();
        let total = ids.len();
        let prev_title = if pos > 0 {
            s.items
                .iter()
                .find(|it| it.id == ids[pos - 1])
                .map(|it| it.title.clone())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let next_title = if pos + 1 < ids.len() {
            s.items
                .iter()
                .find(|it| it.id == ids[pos + 1])
                .map(|it| it.title.clone())
                .unwrap_or_default()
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
                                .shortcut("[")
                                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                                    if pos > 0 {
                                        open_article(s, &prev_ids[pos - 1], tx);
                                    }
                                })
                                .build(k),
                        )
                        .child(text(format!("{} / {}", pos + 1, total)).font(meta_style()).color(k.c.text_muted))
                        .child(
                            Button::new("下一篇")
                                .variant(ButtonVariant::Neutral)
                                .control_size(ControlSize::Small)
                                .shortcut("]")
                                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                                    if pos + 1 < next_ids.len() {
                                        open_article(s, &next_ids[pos + 1], tx);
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
    if s.read.get(&s.open_id).map(|r| r.read).unwrap_or(false) {
        return;
    }
    let Some(item) = s.items.iter().find(|it| it.id == s.open_id) else { return };
    if item.kind == "video" || item.kind == "podcast" {
        return;
    }
    let dwell = now - s.reader_opened_at;
    let at_bottom = s.scroll_d > 0.0 && s.scroll_y + 24.0 >= s.scroll_d;
    if (at_bottom && dwell >= 15_000) || dwell >= 180_000 {
        set_read_local(s, &s.open_id.clone(), true, "auto");
    }
}

fn reader_toolbar(s: &AppState, k: &Kit) -> El {
    row()
        .gap(6.0)
        .items_center()
        .child(
            Button::new("目录")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| s.toc_open = !s.toc_open)
                .build(k),
        )
        .child(
            Button::new("A-")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| {
                    s.reader_font = s.reader_font.saturating_sub(1);
                    persist_reader_prefs(s);
                })
                .build(k),
        )
        .child(
            Button::new("A+")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| {
                    s.reader_font = (s.reader_font + 1).min(3);
                    persist_reader_prefs(s);
                })
                .build(k),
        )
        .child(theme_btn(s, k, "纸张", "paper"))
        .child(theme_btn(s, k, "亮色", "light"))
        .child(theme_btn(s, k, "护眼", "sepia"))
        .child(theme_btn(s, k, "深色", "dark"))
        .child(
            Button::new("同步阅读版")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| sync_open_reader(s, false))
                .build(k),
        )
        .child(
            Button::new("抓取原网页正文")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| sync_open_reader(s, true))
                .build(k),
        )
}

fn theme_btn(s: &AppState, k: &Kit, label: &'static str, theme: &'static str) -> El {
    Button::new(label)
        .variant(if s.reader_theme == theme {
            ButtonVariant::Neutral
        } else {
            ButtonVariant::Ghost
        })
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut AppState| {
            s.reader_theme = theme.into();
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
        let _ = db.set_meta("reader_theme", &s.reader_theme);
    }
}

fn reader_header_pills(s: &AppState, k: &Kit, item: Option<&Item>, source: &str, category: &str, date: &str) -> El {
    let kind = item.map(|it| it.kind.as_str()).unwrap_or("");
    let mut row_el = row().gap(8.0).items_center();
    for pill in crate::labels::header_pills(source, category, kind) {
        row_el = row_el.child(meta_pill(&pill, k, s));
    }
    if let Some(item) = item {
        if let Some(topic_id) = item.topic_ids.first() {
            if let Some(topic) = s.topics.iter().find(|t| &t.id == topic_id) {
                let open = topic.id.clone();
                let title = topic.title.clone();
                row_el = row_el.child(
                    el()
                        .px(7.0)
                        .py(2.0)
                        .radius(7.0)
                        .fill(k.alpha(k.c.text_accent, 0.10))
                        .on_press(move |s: &mut AppState| {
                            s.open_topic = open.clone();
                            s.page = Page::Topic;
                        })
                        .child(text(title).font(meta_style()).color(k.c.text_accent)),
                );
            }
        }
    }
    row_el.child(text(date.to_string()).font(meta_style()).color(k.c.text_muted))
}

fn toc_panel(s: &AppState, k: &Kit, body: &str) -> El {
    if !s.toc_open {
        return el().h(0.0);
    }
    let doc = crate::html::parse_html_cached(&format!("{}:toc", s.open_id), body);
    let jumps = crate::html::heading_offsets_with_images(&doc, reader_px(s), reader_chrome_h(s), |key| {
        s.image_dims.get(key).copied()
    });
    let active = crate::html::active_heading(&jumps, s.scroll_y)
        .map(|j| j.id.clone())
        .unwrap_or_else(|| s.toc_active.clone());
    let mut panel = col().w_full().gap(4.0).padding(10.0).fill(card_fill(s, k));
    panel = panel.child(text("目录").font(title_style()).color(k.c.text_strong));
    for jump in jumps {
        let needle = jump.id.clone();
        let y = jump.y;
        let is_active = active == jump.id || s.toc_active == jump.id;
        panel = panel.child(
            text(format!("{}{}", "  ".repeat(jump.level.saturating_sub(1) as usize), jump.title))
                .font(meta_style())
                .color(if is_active { k.c.text_strong } else { k.c.text_accent })
                .wrap()
                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                    s.toc_active = needle.clone();
                    s.restore_y = Some(y);
                    tx.scroll_to_y("reader-scroll", y);
                }),
        );
    }
    panel
}

fn reader_chrome_h(s: &AppState) -> f32 {
    let mut h = 12.0 + 28.0 + 72.0 + 28.0;
    if let Some(item) = s.items.iter().find(|it| it.id == s.open_id) {
        if !item.takeaway.is_empty() {
            h += 78.0;
        }
        if item.comment_count() > 0 {
            h += if s.comments_open { 220.0 } else { 52.0 };
        }
        if item.kind == "video" || item.kind == "podcast" || item.kind == "book" || item.kind == "series" {
            h += 88.0;
        }
    }
    h
}

fn reader_meta_line(s: &AppState, k: &Kit, item: Option<&Item>) -> El {
    let Some(item) = item else { return el().h(0.0) };
    let mut bits = Vec::new();
    if item.rt > 0 {
        bits.push(format!("约 {} 分钟", item.rt));
    }
    if !item.author.is_empty() {
        bits.push(item.author.clone());
    }
    if !item.date.is_empty() {
        bits.push(item.date.clone());
    }
    let mut block = col().w_full().gap(8.0);
    if !bits.is_empty() {
        block = block.child(text(bits.join(" · ")).font(meta_style()).color(k.c.text_muted));
    }
    if !item.takeaway.is_empty() {
        block = block.child(
            row()
                .w_full()
                .gap(0.0)
                .radius(10.0)
                .child(el().w(3.0).fill(k.c.text_accent))
                .child(
                    col()
                        .grow(1.0)
                        .gap(6.0)
                        .padding(12.0)
                        .fill(card_fill(s, k))
                        .child(text("核心要点 / Takeaway").font(meta_style()).color(k.c.text_accent))
                        .child(text(item.takeaway.clone()).font(reader_body_style(s)).color(k.c.text_weak).wrap()),
                ),
        );
    }
    if let Some(fail) = s.docs.get(&(item.id.clone(), "webFail".into())) {
        if crate::html::looks_like_html(fail) {
            let plain = crate::html::parse_html(fail).visible_text();
            block = block.child(text(plain).font(meta_style()).color(k.c.text_muted).wrap());
        }
    }
    block
}

fn media_reader_panel(s: &AppState, k: &Kit, item: Option<&Item>) -> El {
    let Some(item) = item else { return el().h(0.0) };
    if !matches!(item.kind.as_str(), "video" | "podcast" | "book" | "series") {
        return el().h(0.0);
    }
    let mut card = col()
        .w_full()
        .gap(8.0)
        .padding(12.0)
        .radius(12.0)
        .fill(card_fill(s, k))
        .border(1.0, hairline(s, k));
    card = card.child(media_card_line(item, s, k));
    if item.kind == "video" || item.kind == "podcast" {
        let play_id = item.play_id.clone();
        let duration = item.duration_seconds().max(1);
        let url = item.url.clone();
        if !play_id.is_empty() {
            let seen = s.progress.get(&play_id).map(|r| r.t).unwrap_or(0);
            card = card.child(
                text(format!("播放进度 {seen} / {duration} 秒"))
                    .font(meta_style())
                    .color(k.c.text_muted),
            );
            let play_for_btn = play_id.clone();
            card = card.child(
                Button::new("记下看到这里（+30 秒）")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut AppState| {
                        let next = s.progress.get(&play_for_btn).map(|r| r.t).unwrap_or(0) + 30;
                        save_play_progress(s, &play_for_btn, next, duration);
                    })
                    .build(k),
            );
        }
        if !url.is_empty() {
            card = card.child(
                Button::new("在原站播放 ↗")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut AppState| request_open_external(s, &url, "在原站播放"))
                    .build(k),
            );
        }
    }
    if item.kind == "book" {
        if !item.weread.is_empty() {
            let url = item.weread.clone();
            card = card.child(
                Button::new("前往微信读书 ↗")
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut AppState| request_open_external(s, &url, "前往微信读书"))
                    .build(k),
            );
        }
    }
    if item.kind == "series" {
        for (n, url, part) in item.episodes().into_iter().take(8) {
            let label = if part.is_empty() {
                format!("第 {n} 集 ↗")
            } else {
                format!("第 {n} 集 · {part} ↗")
            };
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
    s.progress.insert(
        play_id.to_string(),
        ProgressRec {
            t,
            d,
            updated_at: now_ms(),
            dirty: true,
        },
    );
    if s.demo {
        return;
    }
    if let Ok(db) = Db::open(&s.home) {
        let _ = db.set_video_progress(play_id, t, d);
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
    let mut block = col()
        .w_full()
        .gap(8.0)
        .padding(12.0)
        .radius(12.0)
        .fill(card_fill(s, k))
        .border(1.0, hairline(s, k))
        .child(
            text(format!(
                "{} 评论精选 · {}",
                if s.comments_open { "▾" } else { "▸" },
                comments.picks.len()
            ))
            .font(title_style())
            .color(k.c.text_strong)
            .on_press(|s: &mut AppState| s.comments_open = !s.comments_open),
        );
    if !comments.gist.is_empty() {
        block = block.child(text(comments.gist.clone()).font(body_style()).color(k.c.text_weak).wrap());
    }
    if !s.comments_open {
        return block;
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
                text("打开原评论 ↗")
                    .font(meta_style())
                    .color(k.c.text_accent)
                    .on_press(move |s: &mut AppState| request_open_external(s, &url, "打开原评论")),
            );
        }
        block = block.child(card);
    }
    if !comments.kind.is_empty() || !comments.fetched_at.is_empty() {
        block = block.child(
            text(format!("{} · {}", comments.kind, comments.fetched_at))
                .font(meta_style())
                .color(k.c.text_muted),
        );
    }
    block
}

fn no_reader_card(s: &AppState, k: &Kit, item: Option<&Item>) -> El {
    let Some(item) = item else {
        return text("这篇还没有阅读版。").font(body_style()).color(k.c.text_weak);
    };
    let mut card = col()
        .w_full()
        .gap(10.0)
        .padding(14.0)
        .radius(12.0)
        .fill(card_fill(s, k))
        .child(text(if item.has_reader() { "阅读版还没同步到本地" } else { "这篇还没有阅读版" }).font(title_style()).color(k.c.text_strong))
        .child(text(item.takeaway.clone()).font(body_style()).color(k.c.text_weak).wrap())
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
        actions.push(("打开公众号原文 ↗".into(), item.mp.clone()));
    }
    if !item.weread.is_empty() {
        actions.push(("前往微信读书 ↗".into(), item.weread.clone()));
    }
    if !item.raw_url.is_empty() {
        actions.push(("打开备份页 ↗".into(), item.raw_url.clone()));
    }
    if !item.url.is_empty() {
        actions.push(("打开原文 ↗".into(), item.url.clone()));
    }
    if !item.play_id.is_empty() || item.kind == "video" || item.kind == "podcast" {
        if !item.url.is_empty() {
            actions.push(("在原站播放 ↗".into(), item.url.clone()));
        }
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

fn reader_body(s: &AppState, k: &Kit, body: &str, tab_key: &str) -> El {
    if body.trim().is_empty() {
        return text("这篇正文还没有缓存。同步或联网打开后会保存到本地。")
            .font(body_style())
            .color(k.c.text_muted)
            .wrap();
    }
    if crate::html::looks_like_html(body) {
        let mut html;
        if let Some(item) = s.items.iter().find(|it| it.id == s.open_id) {
            let mut doc = crate::html::parse_html_cached(&format!("{}:{}:{}", s.open_id, tab_key, fnv_key(body)), body);
            crate::html::strip_duplicate_title(&mut doc, &item.title);
            html = crate::html::html_to_markdown(body);
            if let Some(first) = doc.blocks.first() {
                let _ = first;
            }
            // Drop a leading markdown heading that repeats the header title.
            let title = item.title.trim();
            if !title.is_empty() {
                let marker = format!("# {title}");
                if html.trim_start().starts_with(&marker) {
                    html = html.trim_start().replacen(&marker, "", 1);
                }
            }
        } else {
            html = crate::html::html_to_markdown(body);
        }
        let _ = tab_key;
        let mut doc = crate::html::parse_html_cached(&format!("{}:{}:{}", s.open_id, tab_key, fnv_key(body)), body);
        if let Some(item) = s.items.iter().find(|it| it.id == s.open_id) {
            crate::html::strip_duplicate_title(&mut doc, &item.title);
        }
        if html.trim().is_empty() {
            return render_html_doc(s, k, &doc);
        }
        let style = reader_md_style(s, k);
        return col().w_full().gap(12.0).child(
            Markdown::new(html)
                .key(format!("html-{}-{}-{}", s.open_id, s.reader_tab, s.reader_font))
                .style(style)
                .selectable(true)
                .windowed(true)
                .missing_image(MissingImage::AltText)
                .images(|src| md_images().lock().ok().and_then(|m| m.get(src).cloned()))
                .image_frame(|el, frame| {
                    let src = frame.src.to_string();
                    let alt = frame.alt.to_string();
                    el.on_press(move |s: &mut AppState| {
                        s.lightbox = Some((src.clone(), alt.clone()));
                    })
                })
                .on_link(|s: &mut AppState, url| request_open_external(s, url, "正文链接"))
                .build(k),
        );
    }
    let style = reader_md_style(s, k);
    Markdown::new(body.to_string())
        .key(format!("md-{}-{}-{}", s.open_id, s.reader_tab, s.reader_font))
        .style(style)
        .selectable(true)
        .windowed(true)
        .missing_image(MissingImage::AltText)
        .images(|src| md_images().lock().ok().and_then(|m| m.get(src).cloned()))
        .image_frame(|el, frame| {
            let src = frame.src.to_string();
            let alt = frame.alt.to_string();
            el.on_press(move |s: &mut AppState| {
                s.lightbox = Some((src.clone(), alt.clone()));
            })
        })
        .on_link(|s: &mut AppState, url| request_open_external(s, url, "正文链接"))
        .build(k)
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
        Paragraph { text: body, links } => {
            let mut md = body.clone();
            for (label, href) in links {
                if !label.is_empty() && md.contains(label) {
                    let shown = if (href.starts_with("http://") || href.starts_with("https://")) && !label.contains('↗') {
                        format!("{label} ↗")
                    } else {
                        label.clone()
                    };
                    md = md.replacen(label, &format!("[{shown}]({href})"), 1);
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
                text(if alt.is_empty() { "图片将在同步后显示".into() } else { alt.clone() })
                    .font(meta_style())
                    .color(k.c.text_muted)
                    .wrap()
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

fn body_starts_with_title(body: &str, title: &str) -> bool {
    let Some(line) = body.lines().find(|line| !line.trim().is_empty()) else {
        return false;
    };
    let heading = line.trim().trim_start_matches('#').trim();
    !title.is_empty() && (heading == title || line.contains(title))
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
        timeline = timeline.child(
            text("这个主题还没有关联文章。")
                .font(body_style())
                .color(k.c.text_muted),
        );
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
                .fill(card_fill(s, k))
                .border(1.0, hairline(s, k))
                .hover_fill(k.c.hover)
                .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &open_id, tx))
                .child(text(item.date.clone()).font(meta_style()).color(k.c.text_muted))
                .child(text(item.title.clone()).font(title_style()).color(k.c.text_strong).wrap())
                .child(text(crate::labels::source_label(&item.source)).font(meta_style()).color(k.c.text_weak));
            let body = if index == last {
                card
            } else {
                col().grow(1.0).child(card).child(el().h(16.0))
            };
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
            row().px(24.0).py(4.0).gap(8.0).child(
                Button::new("返回主题")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| s.page = Page::Topics)
                    .build(k),
            ).child(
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
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(
                    col()
                        .w_full()
                        .items_center()
                        .child(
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

fn todo_view(s: &AppState, k: &Kit) -> El {
    let mut list = col().w_full().gap(10.0).padding(24.0).max_w(860.0);
    let live: Vec<&TodoItem> = s.todos.iter().filter(|t| !t.deleted).collect();
    if live.is_empty() {
        list = list.child(text("还没有书签。在文章里按 B，或点「加入书签」。").font(body_style()).color(k.c.text_weak).wrap());
    }
    for todo in live {
        let id = todo.id.clone();
        let feed = if todo.feed_id.is_empty() { todo.id.clone() } else { todo.feed_id.clone() };
        let selected = s.selected_id == feed;
        list = list.child(
            row()
                .key(format!("todo-{}", todo.id))
                .w_full()
                .gap(12.0)
                .items_center()
                .padding(14.0)
                .radius(12.0)
                .fill(if selected { k.alpha(k.c.text_accent, 0.10) } else { card_fill(s, k) })
                .border(1.0, if selected { k.c.border_focus } else { hairline(s, k) })
                .child(
                    col()
                        .grow(1.0)
                        .gap(4.0)
                        .on_press(move |s: &mut AppState, tx: &mut Tx| {
                            s.selected_id = feed.clone();
                            open_article(s, &feed, tx);
                        })
                        .child(text(todo.title.clone()).font(title_style()).color(k.c.text_strong).wrap())
                        .child(text(format!("{} · {}", todo.date, todo.status)).font(meta_style()).color(k.c.text_muted)),
                )
                .child(
                    Button::new("移除")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut AppState| remove_bookmark(s, &id))
                        .build(k),
                ),
        );
    }
    col()
        .grow(1.0)
        .min_h(0.0)
        .child(
            col()
                .key("todo-scroll")
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(col().w_full().items_center().child(list)),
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
    let appearance = col().gap(10.0).child(
        Switch::new(s.dark)
            .label("深色外观")
            .on_toggle_tx(|s: &mut AppState, tx: &mut Tx| toggle_theme(s, tx))
            .build(k),
    ).child(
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
        .child(
            text(format!("当前缓存目录 {}", s.home.display()))
                .font(body_style())
                .color(k.c.text_weak)
                .wrap(),
        )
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
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| start_reader_sync(s))
                .build(k),
        )
        .child(
            Button::new("预缓存全部未读")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| {
                    s.precache_all = true;
                    s.precache_n = s.items.len() as u32;
                    start_sync(s, true);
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
                    .variant(ButtonVariant::Neutral)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| {
                        if let Ok(n) = s.precache_edit.text.trim().parse::<u32>() {
                            s.precache_n = n.clamp(1, 200);
                        }
                        start_sync(s, true);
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
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            col()
                .key("settings-scroll")
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(
                    col()
                        .w_full()
                        .items_center()
                        .child(
                            col()
                                .w_full()
                                .max_w(680.0)
                                .gap(10.0)
                                .padding(18.0)
                                .child(settings_section(
                                    s,
                                    k,
                                    "服务器连接",
                                    "主站是 kufeed.app，镜像是 kufeed.pages.dev。保存后下次同步使用新地址。",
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
                                    "预缓存会把最近文章和书签的摘要、正文和配图放到本地。",
                                    cache,
                                ))
                                .child(settings_section(
                                    s,
                                    k,
                                    "账号",
                                    "退出后仍可阅读已经缓存在这台电脑上的文章。",
                                    account,
                                )),
                        ),
                ),
        )
}

fn shortcuts_dialog(s: &AppState, k: &Kit, overlays: &mut Vec<El>) {
    let mut body = col().gap(16.0).w_full();
    for (group, rows) in keys::SHORTCUT_GROUPS {
        let mut section = col().gap(6.0).child(
            text((*group).to_string())
                .font(TextStyle::new(13.0, 650.0).lh(18.0))
                .color(k.c.text_strong),
        );
        for (keys_label, action) in *rows {
            section = section.child(
                row()
                    .w_full()
                    .gap(12.0)
                    .items_center()
                    .child(el().w(168.0).child(keycap(keys_label, k)))
                    .child(text((*action).to_string()).font(body_style()).color(k.c.text_weak)),
            );
        }
        body = body.child(section);
    }
    let _ = s;
    Dialog::new("shortcuts", "快捷键一览")
        .description("输入框获得焦点时，单键快捷键不会触发。Esc 仍可关闭。")
        .open(true)
        .fit()
        .width(560.0)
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

fn open_item_composer(s: &mut AppState) {
    let Some(item) = s.items.iter().find(|it| it.id == s.open_id).cloned() else {
        return;
    };
    s.composer_open = true;
    s.composer_id.clear();
    s.composer_ref = crate::creator::item_ref(&item.id);
    s.composer_topic = item.topic_ids.first().cloned().unwrap_or_default();
    s.composer_items = vec![item.id.clone()];
    s.composer_snaps = vec![snapshot_of(&item)];
    s.composer_label = TextEdit::default();
    s.composer_angle = TextEdit::default();
    s.composer_title = TextEdit::new(&item.title);
    refresh_creator(s);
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
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        if let (Ok(mut client), Ok(db)) = (Client::new(server, jar), Db::open(&home)) {
            for url in urls {
                let _ = sync::fetch_image(&mut client, &db, &url, image_max);
            }
        }
        handle.update(|s, _| load_creator_disk_images(s));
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
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result = (|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            sync::pull_creator(&mut client, &db)
        })();
        handle.update(move |s, _| match result {
            Ok(state) => {
                s.creator = state;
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
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result = (|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            let state = sync::post_creator(&mut client, &db, &body)?;
            let _ = client.jar.save(&cookie_path(&home));
            Ok::<_, String>(state)
        })();
        handle.update(move |s, _| match result {
            Ok(state) => {
                s.creator = state;
                s.composer_open = false;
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
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result = (|| {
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
                let body = crate::creator::create_task_body(&title, &platform, &style, &angle, &items, &snaps, &idea_ids);
                last = Some(sync::post_creator(&mut client, &db, &body)?);
            }
            let _ = client.jar.save(&cookie_path(&home));
            last.ok_or_else(|| "没有创建任务".to_string())
        })();
        handle.update(move |s, _| match result {
            Ok(state) => {
                s.creator = state;
                s.composer_open = false;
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
        body = body.child(text(snap.title.clone()).font(meta_style()).color(k.c.text_weak).wrap());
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
        .child(TextInput::new(&s.composer_angle).label("创作角度 / 想法").placeholder("写下这篇要怎么写").width(None).on_edit(|s: &mut AppState| &mut s.composer_angle).build(k))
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
            .child(Button::new("取消").variant(ButtonVariant::Ghost).control_size(ControlSize::Small).on_press(|s: &mut AppState| s.composer_open = false).build(k)),
    );
    Dialog::new("creator-composer", "创作")
        .description("先存思路，或直接发起创作任务。")
        .open(true)
        .fit()
        .width(560.0)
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
                    Button::new(&format!("{rating}"))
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
    open_item_composer(s);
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

fn open_people_item(s: &mut AppState, item_id: &str, feed: &str, url: &str, tx: &mut Tx) {
    s.reader_from_people = true;
    if !feed.is_empty() && s.items.iter().any(|it| it.id == feed) {
        open_article(s, feed, tx);
        s.reader_from_people = true;
        return;
    }
    if !feed.is_empty() {
        open_article(s, feed, tx);
        s.reader_from_people = true;
        return;
    }
    s.open_id = item_id.to_string();
    s.page = Page::Reader;
    s.reader_tab = 0;
    if let Some(item) = s.people.items.iter().find(|it| it.id == item_id) {
        if !item.gist.is_empty() {
            s.docs.insert((item_id.to_string(), "sum".into()), format!("<p>{}</p>", item.gist));
        }
    }
    if let Ok(db) = Db::open(&s.home) {
        if let Ok(docs) = db.load_documents_for(item_id) {
            s.docs.extend(docs);
        }
    }
    fetch_people_article(s, item_id, url);
}

fn fetch_people_article(s: &mut AppState, id: &str, url: &str) {
    if s.demo || url.is_empty() {
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    let id = id.to_string();
    let url = url.to_string();
    let server = s.server.clone();
    let home = s.home.clone();
    let image_max = s.image_max;
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result = (|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            if db.document(&id, "web").ok().flatten().is_none() {
                sync::fetch_external_article(&mut client, &db, &id, &url, image_max)?;
            }
            Ok::<_, String>(())
        })();
        handle.update(move |s, _| {
            if let Ok(db) = Db::open(&s.home) {
                if let Ok(docs) = db.load_documents_for(&s.open_id) {
                    s.docs.extend(docs);
                }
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
    let body = s.docs.get(&(s.open_id.clone(), tab)).cloned().unwrap_or_default();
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
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result = (|| {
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
            let html = zh
                .split("\n\n")
                .map(|p| format!("<p>{}</p>", p.replace('<', "&lt;")))
                .collect::<String>();
            db.put_document(&id, "zh", &html).map_err(|e| e.to_string())?;
            Ok::<_, String>(())
        })();
        handle.update(move |s, _| match result {
            Ok(()) => {
                if let Ok(db) = Db::open(&s.home) {
                    if let Ok(docs) = db.load_documents_for(&s.open_id) {
                        s.docs.extend(docs);
                    }
                }
                s.toast = "已译成中文".into();
                s.toast_until = now_ms() + 2200;
            }
            Err(err) => {
                s.toast = err;
                s.toast_until = now_ms() + 3600;
            }
        });
    });
}

fn open_article(s: &mut AppState, id: &str, tx: &mut Tx) {
    s.reader_from_people = false;
    s.open_id = id.to_string();
    s.page = Page::Reader;
    s.reader_tab = 0;
    s.reader_opened_at = now_ms();
    s.comments_open = false;
    s.toc_open = false;
    if let Ok(db) = Db::open(&s.home) {
        if let Ok(docs) = db.load_documents_for(id) {
            s.docs.extend(docs);
        }
        let tab = reader_tab_keys(s).first().cloned().unwrap_or_else(|| "sum".into());
        if let Ok(Some(y)) = db.reader_pos(id, &tab) {
            s.restore_y = Some(y);
            tx.scroll_to_y("reader-scroll", y);
        }
    }
    load_disk_images(s);
    if !s.demo {
        fetch_open_article(s);
    }
}

fn set_read_local(s: &mut AppState, id: &str, read: bool, how: &str) {
    let at = now_ms();
    s.read.insert(
        id.to_string(),
        ReadRec {
            read,
            at,
            how: how.into(),
            dirty: true,
        },
    );
    if !s.demo {
        if let Ok(db) = Db::open(&s.home) {
            let _ = db.set_read(id, read, at, how);
        }
    }
}

fn action_id(s: &AppState) -> String {
    if s.page == Page::Reader && !s.open_id.is_empty() {
        return s.open_id.clone();
    }
    if !s.selected_id.is_empty() {
        return s.selected_id.clone();
    }
    visible_ids(s).first().cloned().unwrap_or_default()
}

fn toggle_theme(s: &mut AppState, tx: &mut Tx) {
    s.dark = !s.dark;
    tx.set_color_scheme(if s.dark {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    });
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
    let next = !s.read.get(&id).map(|r| r.read).unwrap_or(false);
    set_read_local(s, &id, next, "manual");
}

fn toggle_bookmark_id(s: &mut AppState, id: &str) {
    let prev = s.selected_id.clone();
    s.selected_id = id.to_string();
    toggle_bookmark(s);
    s.selected_id = prev;
}

fn toggle_bookmark(s: &mut AppState) {
    let id = action_id(s);
    let Some(item) = s.items.iter().find(|it| it.id == id).cloned() else { return };
    let exists = s.todos.iter().any(|t| !t.deleted && (t.id == id || t.feed_id == id));
    if s.demo {
        if exists {
            s.todos.retain(|t| t.id != id);
        } else {
            s.todos.push(TodoItem {
                id: id.clone(),
                title: item.title,
                category: item.category,
                date: item.date,
                url: item.url,
                note: String::new(),
                kind: item.kind,
                feed_id: id,
                source: "site".into(),
                status: "todo".into(),
                deleted: false,
                added_at: now_ms(),
                updated_at: now_ms(),
                dirty: false,
            });
        }
        return;
    }
    if let Ok(db) = Db::open(&s.home) {
        if exists {
            let _ = db.enqueue_todo(&crate::model::TodoOp::Remove { id: id.clone() });
        } else {
            let _ = db.enqueue_todo(&crate::model::TodoOp::Add {
                item: draft_from_item(&item),
            });
        }
        s.todos = db.load_todos().unwrap_or_default();
    }
}

fn remove_bookmark(s: &mut AppState, id: &str) {
    if s.demo {
        s.todos.retain(|t| t.id != id);
        return;
    }
    if let Ok(db) = Db::open(&s.home) {
        let _ = db.enqueue_todo(&crate::model::TodoOp::Remove { id: id.to_string() });
        s.todos = db.load_todos().unwrap_or_default();
    }
}

fn precache_status_line(s: &AppState) -> String {
    if s.demo {
        return "演示数据已包含摘要、正文配图和观点样例。".into();
    }
    if let Ok(db) = Db::open(&s.home) {
        if let Ok(Some(status)) = db.meta("precache_status") {
            if !status.is_empty() {
                return status;
            }
        }
        let people = db.meta("people_json").ok().flatten().is_some();
        return if people {
            "观点 people.json 已缓存在本地。全量预缓存会拉取未读摘要、加密分片和封面。".into()
        } else {
            "尚未缓存观点数据。同步或全量预缓存会拉取 /people.json、未读摘要、加密分片和封面。".into()
        };
    }
    "预缓存状态未知。".into()
}

fn persist_progress(s: &mut AppState) {
    if s.demo || s.open_id.is_empty() {
        return;
    }
    let tab = reader_tab_keys(s)
        .get(s.reader_tab)
        .cloned()
        .unwrap_or_else(|| "sum".into());
    if let Ok(db) = Db::open(&s.home) {
        let _ = db.set_reader_pos(&s.open_id, &tab, s.scroll_y);
    }
}

fn apply_cache_dir(s: &mut AppState, restore_default: bool) {
    let target = if restore_default {
        default_home()
    } else {
        PathBuf::from(s.cache_edit.text.trim())
    };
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
    s.home = if cache_dir_overridden() { app_home() } else { prepared };
    s.cache_edit = TextEdit::new(s.home.to_string_lossy().to_string());
    if let Ok(db) = Db::open(&s.home) {
        reload_db(s, &db);
    }
    s.toast = format!("已切换缓存目录 {}", s.home.display());
    s.toast_until = now_ms() + 4000;
}

fn save_server(s: &mut AppState) {
    let next = s.server_edit.text.trim().trim_end_matches('/').to_string();
    if crate::api::origin_pair(&next).is_err() {
        s.status = "服务器地址无效".into();
        return;
    }
    s.server = next;
    if !s.demo {
        if let Ok(db) = Db::open(&s.home) {
            let _ = db.set_meta("server", &s.server);
        }
    }
    s.status = format!("服务器已设为 {}", s.server);
}

fn save_image_max(s: &mut AppState) {
    let Ok(mb) = s.image_max_edit.text.trim().parse::<u64>() else {
        s.status = "图片缓存上限需要是数字".into();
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
    s.status = format!("图片缓存上限已设为 {mb} MB");
}

fn clear_images(s: &mut AppState) {
    if s.demo {
        s.image_usage = 0;
        return;
    }
    if let Ok(db) = Db::open(&s.home) {
        let _ = db.clear_images();
        s.image_usage = 0;
        s.images.clear();
        publish_images(s);
    }
}

fn start_login(s: &mut AppState) {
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
    let home = s.home.clone();
    s.link = Link::Syncing;
    s.login_error.clear();
    s.status = "正在登录".into();
    std::thread::spawn(move || {
        let result = (|| {
            let mut client = Client::new(server, CookieJar::default()).map_err(|e| e.to_string())?;
            let account = sync::login(&mut client, &user, &pass)?;
            client.jar.save(&cookie_path(&home)).map_err(|e| e.to_string())?;
            if let Ok(db) = Db::open(&home) {
                let _ = db.set_meta("username", &account.username);
            }
            Ok::<_, String>((account, client.jar))
        })();
        handle.update(move |s, _| match result {
            Ok((account, _jar)) => {
                s.signed_in = true;
                s.page = Page::Feed;
                s.username_label = account.username;
                s.password = TextEdit::default();
                s.login_error.clear();
                start_sync(s, true);
            }
            Err(err) => {
                s.link = Link::Offline;
                s.login_error = err;
                s.status = "登录失败".into();
                s.page = Page::Login;
            }
        });
    });
}

fn start_logout(s: &mut AppState) {
    if s.demo {
        s.signed_in = false;
        s.page = Page::Login;
        return;
    }
    let server = s.server.clone();
    let home = s.home.clone();
    let jar = CookieJar::load(&cookie_path(&home));
    if let Some(handle) = s.handle.clone() {
        std::thread::spawn(move || {
            if let Ok(mut client) = Client::new(server, jar) {
                sync::logout(&mut client);
            }
            let _ = std::fs::remove_file(cookie_path(&home));
            handle.update(|s, _| {
                s.signed_in = false;
                s.page = Page::Login;
                s.username_label.clear();
                s.link = Link::Offline;
                s.status = "已退出".into();
            });
        });
    }
    s.signed_in = false;
    s.page = Page::Login;
}

fn start_sync(s: &mut AppState, precache_now: bool) {
    if s.demo || headless_capture() || s.syncing {
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    s.syncing = true;
    s.link = Link::Syncing;
    s.status = "正在同步".into();
    let server = s.server.clone();
    let home = s.home.clone();
    let image_max = s.image_max;
    let precache_n = s.precache_n as usize;
    let auto = s.auto_precache || precache_now;
    s.last_sync_try = now_ms();
    let prefer = {
        let mut ids = visible_ids(s);
        if !s.open_id.is_empty() {
            ids.insert(0, s.open_id.clone());
        }
        ids.truncate(16);
        ids
    };
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let outcome = (|| {
            let mut client = Client::new(server.clone(), jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            let outcome = sync::sync_all(&mut client, &db, precache_n, image_max, false);
            let _ = client.jar.save(&cookie_path(&home));
            Ok::<_, String>(outcome)
        })();
        let handle_bg = handle.clone();
        let home_bg = home.clone();
        let server_bg = server.clone();
        handle.update(move |s, _| {
            s.syncing = false;
            s.last_sync_try = now_ms();
            match outcome {
                Ok(out) if out.unauthorized => {
                    s.signed_in = false;
                    s.page = Page::Login;
                    s.link = Link::Online;
                    s.status = out.message;
                }
                Ok(out) => {
                    s.link = if out.online { Link::Online } else { Link::Offline };
                    s.status = out.message.clone();
                    s.toast = out.message;
                    s.toast_until = now_ms() + 4000;
                    if let Some(account) = out.account {
                        s.username_label = account.username;
                        s.signed_in = true;
                    }
                    if let Ok(db) = Db::open(&s.home) {
                        reload_db(s, &db);
                    }
                    load_disk_images(s);
                    if auto && out.online {
                        start_reading_cache(s, prefer, precache_n);
                    }
                }
                Err(err) => {
                    s.link = Link::Offline;
                    s.status = format!("离线：{err}");
                }
            }
        });
        let _ = (handle_bg, home_bg, server_bg);
    });
}

fn start_reading_cache(s: &mut AppState, prefer: Vec<String>, limit: usize) {
    if s.demo || s.caching {
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    s.caching = true;
    s.cache_done = 0;
    s.cache_total = limit;
    s.status = format!("正在按阅读顺序缓存正文 0/{limit}");
    let server = s.server.clone();
    let home = s.home.clone();
    let image_max = s.image_max;
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result = (|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            let progress = handle.clone();
            sync::precache_reading_order(&mut client, &db, &prefer, limit, image_max, |done, total, _| {
                progress.update(move |s, _| {
                    s.cache_done = done;
                    s.cache_total = total;
                    s.status = format!("正在按阅读顺序缓存正文 {done}/{total}");
                });
            })
        })();
        handle.update(move |s, _| {
            s.caching = false;
            match result {
                Ok(done) => {
                    s.cache_done = done;
                    s.status = format!("已同步 · 正文 {done}/{} ", s.cache_total);
                    if let Ok(db) = Db::open(&s.home) {
                        reload_db(s, &db);
                    }
                    load_disk_images(s);
                }
                Err(err) => {
                    s.status = format!("目录已同步，正文缓存未完成：{err}");
                }
            }
        });
    });
}

fn start_reader_sync(s: &mut AppState) {
    if s.demo || headless_capture() || s.caching {
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    s.caching = true;
    s.cache_done = 0;
    s.status = "同步阅读版 0/0".into();
    let server = s.server.clone();
    let home = s.home.clone();
    let image_max = s.image_max;
    let limit = s.items.len().max(1);
    let prefer = {
        let mut ids = visible_ids(s);
        if !s.open_id.is_empty() {
            ids.insert(0, s.open_id.clone());
        }
        ids
    };
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result = (|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            sync::refresh_reader_catalog(&mut client, &db)?;
            let progress = handle.clone();
            sync::precache_reading_order(&mut client, &db, &prefer, limit, image_max, |done, total, _| {
                progress.update(move |s, _| {
                    s.cache_done = done;
                    s.cache_total = total;
                    s.status = format!("同步阅读版 {done}/{total}");
                });
            })
        })();
        handle.update(move |s, _| {
            s.caching = false;
            match result {
                Ok(done) => {
                    s.status = format!("同步阅读版完成 {done}/{}", s.cache_total);
                    s.toast = s.status.clone();
                    s.toast_until = now_ms() + 3200;
                    if let Ok(db) = Db::open(&s.home) {
                        reload_db(s, &db);
                    }
                    load_disk_images(s);
                }
                Err(err) => {
                    s.status = format!("同步阅读版失败：{err}");
                    s.toast = s.status.clone();
                    s.toast_until = now_ms() + 4200;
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
    let id = s.open_id.clone();
    let url = s
        .items
        .iter()
        .find(|it| it.id == id)
        .map(|it| it.url.clone())
        .or_else(|| s.people.items.iter().find(|it| it.id == id).map(|it| it.url.clone()))
        .unwrap_or_default();
    let server = s.server.clone();
    let home = s.home.clone();
    let image_max = s.image_max;
    s.status = if extract_page { "正在抓取原网页正文".into() } else { "正在同步这篇阅读版".into() };
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result: Result<(), String> = (|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            if extract_page {
                if url.is_empty() {
                    return Err("这篇没有可抓取的原文链接".into());
                }
                sync::fetch_external_article(&mut client, &db, &id, &url, image_max)?;
            } else {
                sync::refresh_article(&mut client, &db, &id, image_max)?;
                let missing = ["sum", "full", "web"]
                    .iter()
                    .all(|tab| db.document(&id, tab).ok().flatten().is_none());
                if missing && !url.is_empty() {
                    sync::fetch_external_article(&mut client, &db, &id, &url, image_max)?;
                }
            }
            let ready = ["sum", "full", "web"]
                .iter()
                .any(|tab| db.document(&id, tab).ok().flatten().is_some());
            if ready {
                Ok(())
            } else {
                Err("没有拿到阅读版，可以打开原文。".into())
            }
        })();
        handle.update(move |s, _| {
            if let Ok(db) = Db::open(&s.home) {
                if let Ok(docs) = db.load_documents_for(&s.open_id) {
                    s.docs.extend(docs);
                }
                load_disk_images(s);
            }
            match result {
                Ok(()) => {
                    s.status = "这篇阅读版已同步".into();
                    s.toast = s.status.clone();
                    s.toast_until = now_ms() + 2400;
                }
                Err(err) => {
                    s.status = err.clone();
                    s.toast = format!("{err} 可点「打开原文」。");
                    s.toast_until = now_ms() + 4200;
                }
            }
        });
    });
}

fn fetch_open_article(s: &mut AppState) {
    let Some(handle) = s.handle.clone() else { return };
    let id = s.open_id.clone();
    let server = s.server.clone();
    let home = s.home.clone();
    let image_max = s.image_max;
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let result = (|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            sync::fetch_article(&mut client, &db, &id, image_max)?;
            let _ = client.jar.save(&cookie_path(&home));
            Ok::<_, String>(())
        })();
        handle.update(move |s, _| {
            if let Ok(db) = Db::open(&s.home) {
                if let Ok(docs) = db.load_documents_for(&s.open_id) {
                    s.docs.extend(docs);
                }
                load_disk_images(s);
            }
            if result.is_err() {
                s.link = Link::Offline;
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

fn reader_step(s: &mut AppState, delta: i32) -> bool {
    let ids = visible_ids(s);
    let Some(pos) = ids.iter().position(|id| id == &s.open_id) else {
        return false;
    };
    let next = pos as i32 + delta;
    if next < 0 || next >= ids.len() as i32 {
        return false;
    }
    s.open_id = ids[next as usize].clone();
    s.selected_id = s.open_id.clone();
    s.reader_tab = 0;
    s.reader_opened_at = now_ms();
    true
}

fn move_selection(s: &mut AppState, delta: i32) -> Option<String> {
    let ids = if s.page == Page::Todo {
        s.todos
            .iter()
            .filter(|t| !t.deleted)
            .map(|t| if t.feed_id.is_empty() { t.id.clone() } else { t.feed_id.clone() })
            .collect::<Vec<_>>()
    } else {
        visible_ids(s)
    };
    if ids.is_empty() {
        return None;
    }
    let current = if s.page == Page::Reader {
        s.open_id.clone()
    } else {
        s.selected_id.clone()
    };
    let index = ids.iter().position(|id| id == &current).unwrap_or(0) as i32;
    let next = (index + delta).clamp(0, ids.len() as i32 - 1) as usize;
    let id = ids[next].clone();
    s.selected_id = id.clone();
    Some(id)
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

fn open_original(s: &mut AppState) {
    let id = action_id(s);
    let url = s
        .items
        .iter()
        .find(|it| it.id == id)
        .map(|it| it.url.clone())
        .unwrap_or_default();
    if !url.is_empty() {
        request_open_external(s, &url, "原文");
    }
}

/// Apply a shortcut to navigation state. Returns true when the command changed something
/// or was explicitly consumed.
pub(crate) fn apply_command(s: &mut AppState, command: Command) -> bool {
    match command {
        Command::Escape | Command::Back => {
            if s.pending_external.is_some() {
                cancel_external_open(s);
                return true;
            }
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
            if s.page == Page::Feed && !s.search.text.is_empty() && command == Command::Escape {
                s.search = TextEdit::default();
                ensure_selection(s);
                return true;
            }
            if s.page == Page::Reader {
                if command == Command::Back && s.reader_tab > 0 {
                    s.reader_tab -= 1;
                    return true;
                }
                persist_progress(s);
                s.page = if s.reader_from_people { Page::Opinions } else { Page::Feed };
                s.reader_from_people = false;
                return true;
            }
            if s.page == Page::Topic {
                s.page = Page::Topics;
                return true;
            }
            false
        }
        Command::Next => {
            if s.page == Page::Reader {
                reader_step(s, 1)
            } else {
                move_selection(s, 1).is_some()
            }
        }
        Command::Prev => {
            if s.page == Page::Reader {
                reader_step(s, -1)
            } else {
                move_selection(s, -1).is_some()
            }
        }
        Command::Open => {
            if s.pending_external.is_some() {
                confirm_external_open(s);
                return true;
            }
            let id = action_id(s);
            if id.is_empty() || s.page == Page::Reader {
                return false;
            }
            s.open_id = id.clone();
            s.selected_id = id.clone();
            s.page = Page::Reader;
            s.reader_tab = 0;
            true
        }
        Command::OpenOriginal => {
            open_original(s);
            true
        }
        Command::ToggleRead => {
            toggle_read(s);
            true
        }
        Command::ToggleBookmark => {
            toggle_bookmark(s);
            true
        }
        Command::CopyLink => {
            let url = if s.page == Page::Reader {
                s.items.iter().find(|it| it.id == s.open_id).map(|it| it.url.clone()).unwrap_or_default()
            } else {
                s.items.iter().find(|it| it.id == s.selected_id).map(|it| it.url.clone()).unwrap_or_default()
            };
            copy_article_url(s, &url);
            true
        }
        Command::TabSummary => {
            if s.page == Page::Reader {
                s.reader_tab = 0;
                true
            } else {
                false
            }
        }
        Command::TabOriginal => {
            if s.page == Page::Reader {
                s.reader_tab = 1.min(reader_tab_keys(s).len().saturating_sub(1));
                true
            } else {
                false
            }
        }
        Command::TabNext => {
            if s.page == Page::Reader {
                let n = reader_tab_keys(s).len();
                if n == 0 || s.reader_tab + 1 >= n {
                    return false;
                }
                s.reader_tab += 1;
                true
            } else {
                false
            }
        }
        Command::TabPrev => {
            if s.page == Page::Reader && s.reader_tab > 0 {
                s.reader_tab -= 1;
                true
            } else {
                false
            }
        }
        Command::TabToggle => {
            if s.page == Page::Reader {
                let n = reader_tab_keys(s).len().max(1);
                s.reader_tab = (s.reader_tab + 1) % n;
                true
            } else {
                false
            }
        }
        Command::View(n) => {
            if s.page == Page::Reader {
                persist_progress(s);
            }
            s.shortcuts_open = false;
            s.page = match n {
                2 => Page::Topics,
                3 => Page::Todo,
                4 => Page::Settings,
                _ => Page::Feed,
            };
            true
        }
        Command::FocusSearch => {
            if s.page == Page::Reader {
                persist_progress(s);
            }
            s.page = Page::Feed;
            s.shortcuts_open = false;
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
            s.dark = !s.dark;
            if !s.demo {
                if let Ok(db) = Db::open(&s.home) {
                    let _ = db.set_meta("dark", if s.dark { "1" } else { "0" });
                }
            }
            true
        }
        Command::ToggleShortcuts => {
            s.shortcuts_open = !s.shortcuts_open;
            true
        }
    }
}

fn on_key(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let text_focused = tx.text_focused();
    let Some(command) = keys::command_for(&ev.key, ev.mods, text_focused, s.page == Page::Reader) else {
        return false;
    };
    if command == Command::Escape && text_focused {
        tx.blur();
        return true;
    }
    if !apply_command(s, command) {
        return command == Command::Escape;
    }
    match command {
        Command::Next | Command::Prev => {
            if s.page == Page::Reader {
                let id = s.selected_id.clone();
                if !id.is_empty() && id != s.open_id {
                    open_article(s, &id, tx);
                }
            } else if !s.selected_id.is_empty() {
                tx.scroll_into_view(format!("feed-{}", s.selected_id));
            }
        }
        Command::Open => {
            let id = s.open_id.clone();
            if !id.is_empty() {
                open_article(s, &id, tx);
            }
        }
        Command::FocusSearch => {
            tx.focus_in("feed-search", "input", true);
        }
        Command::ToggleTheme => {
            tx.set_color_scheme(if s.dark {
                ColorScheme::Dark
            } else {
                ColorScheme::Light
            });
        }
        _ => {}
    }
    true
}

fn apply_windows_window_icon() {
    #[cfg(windows)]
    {
        std::thread::spawn(|| {
            use std::ffi::OsStr;
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::Foundation::HWND;
            use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                FindWindowW, LoadIconW, SendMessageW, ICON_BIG, ICON_SMALL, WM_SETICON,
            };
            let title: Vec<u16> = OsStr::new("每日推荐").encode_wide().chain(Some(0)).collect();
            for _ in 0..40 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                unsafe {
                    let hwnd: HWND = FindWindowW(std::ptr::null(), title.as_ptr());
                    if hwnd.is_null() {
                        continue;
                    }
                    let module = GetModuleHandleW(std::ptr::null());
                    let icon = LoadIconW(module, 1 as *const u16);
                    if !icon.is_null() {
                        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
                        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icon as isize);
                    }
                    break;
                }
            }
        });
    }
}

pub fn run() {
    let spec = AppSpec {
        min_size: Some((980.0, 680.0)),
        scenes: &[
            ("login", scene_login),
            ("feed", scene_feed),
            ("feed-dark", scene_feed_dark),
            ("reader", scene_reader),
            ("topic", scene_topic),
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
        families: (
            "WenQuanYi Micro Hei, PingFang SC, Hiragino Sans GB, Microsoft YaHei UI, Microsoft YaHei, Noto Sans CJK SC, Noto Sans SC, Droid Sans Fallback, Inter",
            "ui-monospace",
        ),
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("每日推荐", (1180.0, 760.0), boot, view)
    };
    apply_windows_window_icon();
    let app = App::new(spec).color_scheme(ColorScheme::System);
    let handle = app.handle();
    app.init(move || {
        let mut state = boot();
        state.handle = Some(handle);
        state
    })
    .run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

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
        let entries = feed_entries(&state);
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
