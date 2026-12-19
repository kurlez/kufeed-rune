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
    SegmentedControl, Switch, TextInput, glyphs,
};

use crate::keys::{self, Command};

use crate::api::{CookieJar, Client};
use crate::demo;
use crate::model::{Item, ReadRec, TodoItem, Topic};
use crate::paths::{
    absolute_url, app_home, fnv_key, headless_capture, migrate_legacy_default_server, now_ms,
    open_external, DEFAULT_IMAGE_MAX, DEFAULT_PRECACHE, DEFAULT_SERVER, MIRROR_SERVER,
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
    reader_tab: usize,
    open_id: String,
    open_topic: String,
    selected_id: String,
    shortcuts_open: bool,
    username: TextEdit,
    password: TextEdit,
    search: TextEdit,
    server_edit: TextEdit,
    precache_edit: TextEdit,
    image_max_edit: TextEdit,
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
    last_sync_try: f64,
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
            filter: Filter::All,
            source: String::new(),
            category: String::new(),
            reader_tab: 0,
            open_id: String::new(),
            open_topic: String::new(),
            selected_id: String::new(),
            shortcuts_open: false,
            username: TextEdit::default(),
            password: TextEdit::default(),
            search: TextEdit::default(),
            server_edit: TextEdit::new(DEFAULT_SERVER),
            precache_edit: TextEdit::new("30"),
            image_max_edit: TextEdit::new("500"),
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
            last_sync_try: 0.0,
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
        s.link = Link::Online;
        s.status = "演示数据".into();
        return s;
    }
    s.home = app_home();
    if let Ok(db) = Db::open(&s.home) {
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
    s.items = db.load_items().unwrap_or_default();
    s.topics = db.load_topics().unwrap_or_default();
    s.read = db.load_read().unwrap_or_default();
    s.todos = db.load_todos().unwrap_or_default();
    s.docs = db.load_documents().unwrap_or_default();
    s.image_usage = db.image_usage().unwrap_or(0);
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
        publish_images(s);
        s.cache = Some(cache);
        return;
    }
    s.cache = Some(cache);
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
    for item in items.iter().filter(|it| wanted.iter().any(|id| id == &it.id) || it.id == s.open_id) {
        let Some(path) = item.media_path() else { continue };
        let url = absolute_url(&s.server, path);
        let key = fnv_key(&url);
        if let Ok(Some(file)) = db.touch_image(&key) {
            if let Ok(bytes) = std::fs::read(file) {
                let img = cache.load(bytes);
                s.images.insert(url, img);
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
    if s.page == Page::Reader && !s.open_id.is_empty() {
        let stamp = now_ms();
        if stamp - s.last_progress_save > 1500 && s.scroll_d > 0.0 {
            s.last_progress_save = stamp;
            persist_progress(s);
        }
    }
    if s.signed_in && !s.syncing && now - s.last_sync_try > 60.0 {
        s.last_sync_try = now;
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
static ICON_MARK: Icon = Icon {
    name: "df-mark",
    view: 16.0,
    body: r##"<rect x="2" y="2" width="12" height="12" rx="3" fill="currentColor"/><path d="M5 8.2L7.1 10.2L11.2 5.8" stroke="#fffaf4" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"##,
};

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
                .child(icon(&ICON_MARK, 22.0).color(k.c.text_accent))
                .child(
                    col()
                        .gap(1.0)
                        .child(text("每日推荐").font(TextStyle::new(15.0, 650.0).lh(20.0)).color(k.c.text_strong))
                        .child(text("本地优先阅读").font(meta_style()).color(k.c.text_muted)),
                ),
        )
        .child(el().h(8.0))
        .child(nav_item(s, k, "推荐", &ICON_FEED, Page::Feed, current, Some(unread)))
        .child(nav_item(s, k, "主题", &ICON_TOPIC, Page::Topics, current, None))
        .child(nav_item(s, k, "待办", &ICON_TODO, Page::Todo, current, Some(todos)))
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

fn link_label(s: &AppState) -> String {
    match s.link {
        Link::Online => "已同步".into(),
        Link::Offline => "离线缓存".into(),
        Link::Syncing => "正在同步".into(),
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
        Page::Topics | Page::Topic => "主题",
        Page::Todo => "待办",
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
                        .child(icon(&ICON_MARK, 22.0).color(k.c.text_accent))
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

    let mut source_labels = vec!["全部来源".to_string()];
    let sources = source_labels_for(s);
    source_labels.extend(sources.iter().cloned());
    let source_idx = if s.source.is_empty() {
        0
    } else {
        sources.iter().position(|x| x == &s.source).map(|i| i + 1).unwrap_or(0)
    };

    let mut cats = Vec::new();
    for it in &s.items {
        if !it.category.is_empty() && !cats.iter().any(|x| x == &it.category) {
            cats.push(it.category.clone());
        }
    }
    cats.sort();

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
                .child(filter_chips(s, k, &source_labels, source_idx, &cats)),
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
                            count,
                            148.0,
                            |s: &AppState, i| {
                                visible_ids(s)
                                    .get(i)
                                    .cloned()
                                    .unwrap_or_else(|| format!("row-{i}"))
                                    .into()
                            },
                            |s: &AppState, i| feed_row(s, i),
                        ),
                ),
        )
}

fn source_labels_for(s: &AppState) -> Vec<String> {
    let mut sources = Vec::new();
    for it in &s.items {
        if !it.source.is_empty() && !sources.iter().any(|x| x == &it.source) {
            sources.push(it.source.clone());
        }
    }
    sources.sort();
    sources
}

fn filter_chips(s: &AppState, k: &Kit, sources: &[String], source_idx: usize, cats: &[String]) -> El {
    let mut labels = sources.to_vec();
    labels.push("全部分类".into());
    labels.extend(cats.iter().cloned());
    let cat_selected = if s.category.is_empty() {
        0
    } else {
        cats.iter().position(|c| c == &s.category).map(|i| i + 1).unwrap_or(0)
    };
    let source_count = sources.len();
    let cats = cats.to_vec();
    let sources = sources.to_vec();
    let mut row_el = row().gap(6.0).items_center().flex_wrap();
    for (i, label) in labels.iter().enumerate() {
        let active = if i < source_count {
            i == source_idx
        } else {
            i - source_count == cat_selected
        };
        let sources = sources.clone();
        let cats = cats.clone();
        row_el = row_el.child(
            Button::new(label.clone())
                .variant(if active {
                    ButtonVariant::Neutral
                } else {
                    ButtonVariant::Ghost
                })
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| {
                    if i < source_count {
                        s.source = if i == 0 {
                            String::new()
                        } else {
                            sources.get(i).cloned().unwrap_or_default()
                        };
                    } else {
                        let cat_i = i - source_count;
                        s.category = if cat_i == 0 {
                            String::new()
                        } else {
                            cats.get(cat_i - 1).cloned().unwrap_or_default()
                        };
                    }
                    ensure_selection(s);
                })
                .build(k),
        );
    }
    row_el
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
            let read = s.read.get(&it.id).map(|r| r.read).unwrap_or(false);
            match s.filter {
                Filter::Unread if read => return false,
                Filter::Bookmarked if !bookmarked.contains(&it.id) => return false,
                _ => {}
            }
            if q.is_empty() {
                return true;
            }
            if let Some(hits) = &search_hits {
                return hits.contains(&it.id);
            }
            it.search_blob().contains(&q)
                || s.docs
                    .iter()
                    .any(|((id, _), body)| id == &it.id && body.to_lowercase().contains(&q))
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

fn feed_row(s: &AppState, index: usize) -> El {
    let k = kit_of(s);
    let ids = visible_ids(s);
    let Some(id) = ids.get(index) else {
        return el().h(1.0);
    };
    let Some(item) = s.items.iter().find(|it| &it.id == id) else {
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
                                        .shrink()
                                        .truncate(),
                                ),
                        )
                        .child(
                            row()
                                .gap(6.0)
                                .items_center()
                                .child(meta_pill(&item.source, &k, s))
                                .child(meta_pill(&item.category, &k, s))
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
                        .child(
                            text(item.takeaway.clone())
                                .font(body_style())
                                .color(if read { k.c.text_muted } else { k.c.text_weak })
                                .wrap()
                                .max_lines(2),
                        )
                        .child(if let Some(gist) = item.comments.as_ref().map(|c| c.gist.clone()).filter(|g| !g.is_empty()) {
                            text(gist).font(meta_style()).color(k.c.text_muted).wrap().max_lines(2)
                        } else {
                            el().h(0.0)
                        }),
                ),
        )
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
    for tab in ["sum", "full", "web"] {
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
    keys.iter().map(|k| crate::model::tab_label(k)).collect()
}

fn reader_view(s: &AppState, k: &Kit) -> El {
    let item = s.items.iter().find(|it| it.id == s.open_id);
    let title = item.map(|it| it.title.clone()).unwrap_or_else(|| "文章".into());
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
    let show_title = body.is_empty() || !body_starts_with_title(&body, &title);
    let url = item.map(|it| it.url.clone()).unwrap_or_default();
    let source = item.map(|it| it.source.clone()).unwrap_or_default();
    let date = item.map(|it| it.date.clone()).unwrap_or_default();
    let category = item.map(|it| it.category.clone()).unwrap_or_default();
    let read = s.read.get(&s.open_id).map(|r| r.read).unwrap_or(false);
    let bookmarked = s
        .todos
        .iter()
        .any(|t| !t.deleted && (t.id == s.open_id || t.feed_id == s.open_id));
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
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
                            s.page = Page::Feed;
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
                    Button::new("原网页")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .shortcut("V")
                        .on_press(move |_s: &mut AppState| open_external(&url))
                        .build(k),
                ),
        )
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
                                .child(
                                    row()
                                        .gap(8.0)
                                        .items_center()
                                        .child(meta_pill(&source, k, s))
                                        .child(meta_pill(&category, k, s))
                                        .child(text(date).font(meta_style()).color(k.c.text_muted)),
                                )
                                .child(if show_title {
                                    text(title)
                                        .font(reader_title_style())
                                        .color(k.c.text_strong)
                                        .wrap()
                                } else {
                                    el().h(0.0)
                                })
                                .child(reader_meta_line(s, k, item))
                                .child(comments_block(s, k, item))
                                .child(if no_reader {
                                    no_reader_card(s, k, item)
                                } else {
                                    reader_body(s, k, &body, &tab_key)
                                })
                                .child(el().h(32.0)),
                        ),
                ),
        )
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
    let mut block = col().w_full().gap(8.0);
    if !bits.is_empty() {
        block = block.child(text(bits.join(" · ")).font(meta_style()).color(k.c.text_muted));
    }
    if !item.takeaway.is_empty() {
        block = block.child(text(item.takeaway.clone()).font(body_style()).color(k.c.text_weak).wrap());
    }
    if let Some(fail) = s.docs.get(&(item.id.clone(), "webFail".into())) {
        if crate::html::looks_like_html(fail) {
            let plain = crate::html::parse_html(fail).visible_text();
            block = block.child(text(plain).font(meta_style()).color(k.c.text_muted).wrap());
        }
    }
    block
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
            text(format!("评论精选 · {}", comments.picks.len()))
                .font(title_style())
                .color(k.c.text_strong),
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
                    .on_press(move |_s: &mut AppState| open_external(&url)),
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
        .child(text("这篇还没有阅读版").font(title_style()).color(k.c.text_strong))
        .child(text(item.takeaway.clone()).font(body_style()).color(k.c.text_weak).wrap());
    let mut actions: Vec<(String, String)> = Vec::new();
    if !item.mp.is_empty() {
        actions.push(("打开公众号原文".into(), item.mp.clone()));
    }
    if !item.weread.is_empty() {
        actions.push(("在微信读书打开".into(), item.weread.clone()));
    }
    if !item.raw_url.is_empty() {
        actions.push(("打开备份页".into(), item.raw_url.clone()));
    }
    if !item.url.is_empty() {
        actions.push(("打开原文".into(), item.url.clone()));
    }
    if !item.play_id.is_empty() || item.kind == "video" || item.kind == "podcast" {
        if !item.url.is_empty() {
            actions.push(("打开播放页".into(), item.url.clone()));
        }
    }
    for (label, url) in actions {
        card = card.child(
            Button::new(&label)
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(move |_s: &mut AppState| open_external(&url))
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
        let mut doc = crate::html::parse_html(body);
        if let Some(item) = s.items.iter().find(|it| it.id == s.open_id) {
            crate::html::strip_duplicate_title(&mut doc, &item.title);
        }
        let _ = tab_key;
        return render_html_doc(s, k, &doc);
    }
    Markdown::new(body.to_string())
        .key(format!("md-{}-{}", s.open_id, s.reader_tab))
        .selectable(true)
        .windowed(true)
        .missing_image(MissingImage::AltText)
        .images(|src| md_images().lock().ok().and_then(|m| m.get(src).cloned()))
        .on_link(|_s: &mut AppState, url| open_external(url))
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
        Heading { level, text: body, .. } => text(body.clone())
            .font(if *level <= 1 {
                reader_title_style()
            } else if *level == 2 {
                title_style()
            } else {
                body_style()
            })
            .color(k.c.text_strong)
            .wrap()
            .key(format!("html-h-{index}")),
        Paragraph { text: body, links } => {
            let mut col_el = col().w_full().gap(4.0).child(
                text(body.clone()).font(body_style()).color(k.c.text_strong).wrap(),
            );
            for (label, href) in links {
                let url = href.clone();
                let shown = if label.is_empty() { href.clone() } else { label.clone() };
                col_el = col_el.child(
                    text(shown)
                        .font(meta_style())
                        .color(k.c.text_accent)
                        .wrap()
                        .on_press(move |_s: &mut AppState| open_external(&url)),
                );
            }
            col_el
        }
        List { ordered, items } => {
            let mut list = col().w_full().gap(6.0);
            for (i, item) in items.iter().enumerate() {
                let mark = if *ordered { format!("{}. ", i + 1) } else { "• ".into() };
                list = list.child(
                    text(format!("{mark}{item}"))
                        .font(body_style())
                        .color(k.c.text_strong)
                        .wrap(),
                );
            }
            list
        }
        Quote { text: body } => col()
            .w_full()
            .padding(12.0)
            .border(1.0, hairline(s, k))
            .fill(card_fill(s, k))
            .child(text(body.clone()).font(body_style()).color(k.c.text_weak).wrap()),
        Code { text: body, .. } => col()
            .w_full()
            .padding(12.0)
            .fill(card_fill(s, k))
            .child(text(body.clone()).font(meta_style()).color(k.c.text_strong).wrap()),
        Table { headers, rows } => {
            let mut table = col().w_full().gap(4.0);
            if !headers.is_empty() {
                table = table.child(html_table_row(headers, k, true));
            }
            for row_cells in rows {
                table = table.child(html_table_row(row_cells, k, false));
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
                let dims = None::<(f32, f32)>;
                let height = dims.map(|(_, h)| h).unwrap_or(240.0);
                col()
                    .w_full()
                    .gap(6.0)
                    .child(el().w_full().h(height).pixels_fit(img.pixels(), SurfaceFit::Fit))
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
            .child(text(body.clone()).font(body_style()).color(k.c.text_strong).wrap()),
    }
}

fn html_table_row(cells: &[String], k: &Kit, header: bool) -> El {
    let mut r = row().w_full().gap(8.0);
    for cell in cells {
        r = r.child(
            text(cell.clone())
                .font(if header { meta_style() } else { body_style() })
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
                .child(text(item.source.clone()).font(meta_style()).color(k.c.text_weak));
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
            row().px(24.0).py(4.0).child(
                Button::new("返回主题")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut AppState| s.page = Page::Topics)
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
                                        .on_link(|_s: &mut AppState, url| open_external(url))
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
    );
    let cache = col()
        .gap(10.0)
        .child(text(format!("图片缓存 {usage} / {cap}")).font(body_style()).color(k.c.text_weak))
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

fn format_bytes(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    } else if n >= 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{n} B")
    }
}

fn open_article(s: &mut AppState, id: &str, tx: &mut Tx) {
    s.open_id = id.to_string();
    s.page = Page::Reader;
    s.reader_tab = 0;
    if let Ok(db) = Db::open(&s.home) {
        let tab = reader_tab_keys(s).first().cloned().unwrap_or_else(|| "sum".into());
        if let Ok(Some(y)) = db.reader_pos(id, &tab) {
            s.restore_y = Some(y);
            tx.scroll_to_y("reader-scroll", y);
        }
    }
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
    std::thread::spawn(move || {
        let jar = CookieJar::load(&cookie_path(&home));
        let outcome = (|| {
            let mut client = Client::new(server, jar).map_err(|e| e.to_string())?;
            let db = Db::open(&home).map_err(|e| e.to_string())?;
            let outcome = sync::sync_all(&mut client, &db, precache_n, image_max, auto);
            let _ = client.jar.save(&cookie_path(&home));
            Ok::<_, String>(outcome)
        })();
        handle.update(move |s, _| {
            s.syncing = false;
            match outcome {
                Ok(out) if out.unauthorized => {
                    s.signed_in = false;
                    s.page = Page::Login;
                    s.link = Link::Online;
                    s.status = out.message;
                }
                Ok(out) => {
                    s.link = if out.online { Link::Online } else { Link::Offline };
                    s.status = out.message;
                    if let Some(account) = out.account {
                        s.username_label = account.username;
                        s.signed_in = true;
                    }
                    if let Ok(db) = Db::open(&s.home) {
                        reload_db(s, &db);
                    }
                    load_disk_images(s);
                }
                Err(err) => {
                    s.link = Link::Offline;
                    s.status = format!("离线：{err}");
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
                s.docs = db.load_documents().unwrap_or_default();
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

fn open_original(s: &AppState) {
    let id = action_id(s);
    if let Some(item) = s.items.iter().find(|it| it.id == id) {
        if !item.url.is_empty() {
            open_external(&item.url);
        }
    }
}

/// Apply a shortcut to navigation state. Returns true when the command changed something
/// or was explicitly consumed.
pub(crate) fn apply_command(s: &mut AppState, command: Command) -> bool {
    match command {
        Command::Escape | Command::Back => {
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
                persist_progress(s);
                s.page = Page::Feed;
                return true;
            }
            if s.page == Page::Topic {
                s.page = Page::Topics;
                return true;
            }
            false
        }
        Command::Next => move_selection(s, 1).is_some(),
        Command::Prev => move_selection(s, -1).is_some(),
        Command::Open => {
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
            ("shortcuts", scene_shortcuts),
            ("real-reader-01", scene_real_reader_01),
            ("real-reader-02", scene_real_reader_02),
            ("real-reader-03", scene_real_reader_03),
            ("real-topics", scene_real_topics),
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
