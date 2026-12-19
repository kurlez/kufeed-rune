use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use rune::{
    col, el, row, text, App, AppHandle, AppSpec, ColorScheme, Cx, El, GrowthSpec, Image, ImageCache,
    ScrollPos, ScrollSpec, SurfaceFit, TextEdit, Tx, Waker,
};
use rune_kit::{
    math, Badge, BadgeVariant, Button, ButtonVariant, Kit, Markdown, MissingImage, PaletteSeed,
    SegmentedControl, Switch, TextInput,
};

use crate::api::{CookieJar, Client};
use crate::demo;
use crate::model::{Item, ReadRec, TodoItem, Topic};
use crate::paths::{
    absolute_url, app_home, fnv_key, headless_capture, now_ms, open_external, DEFAULT_IMAGE_MAX,
    DEFAULT_PRECACHE, DEFAULT_SERVER, MIRROR_SERVER,
};
use crate::store::{draft_from_item, Db};
use crate::sync;

static MD_IMAGES: OnceLock<Mutex<HashMap<String, Image>>> = OnceLock::new();

fn md_images() -> &'static Mutex<HashMap<String, Image>> {
    MD_IMAGES.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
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
                s.server = server;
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
            let img = cache.rgba(160, 100, demo::poster_rgba(&item.id, 160, 100));
            s.images.insert(key, img);
        }
        let img = cache.rgba(320, 160, demo::poster_rgba("reader", 320, 160));
        s.images.insert("demo://poster/reader".into(), img.clone());
        if let Some(first) = s.items.first() {
            s.images
                .insert(format!("demo://poster/{}", first.id), cache.rgba(320, 160, demo::poster_rgba(&first.id, 320, 160)));
        }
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
    for item in items.iter().take(40) {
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
            bg: rune::hex("#1c1916").unwrap_or(rune::Color::BLACK),
            fg: rune::hex("#f3ece3").unwrap_or(rune::Color::WHITE),
            accent: rune::hex("#e0a07a").unwrap_or(rune::Color::WHITE),
        }
    } else {
        PaletteSeed {
            bg: rune::hex("#f6f1e8").unwrap_or(rune::Color::WHITE),
            fg: rune::hex("#2a241c").unwrap_or(rune::Color::BLACK),
            accent: rune::hex("#9a3f2f").unwrap_or(rune::Color::BLACK),
        }
    };
    Kit::from_palette(seed)
}

pub fn view(s: &AppState, _cx: &mut Cx<AppState>) -> El {
    let k = kit_of(s);
    let body = match s.page {
        Page::Login => login_view(s, &k),
        _ => shell(s, &k),
    };
    col().w_full().h_full().fill(k.c.page).child(body)
}

fn shell(s: &AppState, k: &Kit) -> El {
    row()
        .w_full()
        .h_full()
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
    let item = |label: &'static str, page: Page, current: Page| {
        let active = page == current;
        let mut b = Button::new(label).variant(if active {
            ButtonVariant::Contrast
        } else {
            ButtonVariant::Ghost
        });
        b = b.on_press(move |s: &mut AppState| {
            if s.page == Page::Reader {
                persist_progress(s);
            }
            s.page = page;
        });
        b.build(k)
    };
    col()
        .w(188.0)
        .h_full()
        .fill(k.c.layer_01)
        .padding(16.0)
        .gap(8.0)
        .child(text("每日推荐").font(k.ty.body_medium).color(k.c.text_strong))
        .child(text("本地优先阅读").font(k.ty.small).color(k.c.text_weak))
        .child(item("推荐", Page::Feed, s.page))
        .child(item("主题", Page::Topics, s.page))
        .child(item("待办", Page::Todo, s.page))
        .child(item("设置", Page::Settings, s.page))
        .child(el().grow(1.0))
        .child(
            text(if s.username_label.is_empty() {
                "未登录".to_string()
            } else {
                s.username_label.clone()
            })
            .font(k.ty.small)
            .color(k.c.text_muted),
        )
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
                .px(20.0)
                .py(12.0)
                .child(text(label).font(k.ty.small_medium).color(tone))
                .child(
                    text(s.status.clone())
                        .font(k.ty.small)
                        .color(k.c.text_weak)
                        .shrink()
                        .truncate(),
                )
                .child(el().grow(1.0))
                .child(
                    Button::new(if s.dark { "浅色" } else { "深色" })
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState, tx: &mut Tx| {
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
                        })
                        .build(k),
                )
                .child(
                    Button::new("同步")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut AppState| start_sync(s, true))
                        .build(k),
                ),
        )
        .child(if s.link == Link::Offline {
            row()
                .w_full()
                .px(20.0)
                .py(8.0)
                .fill(k.c.warning.bg)
                .child(
                    text("当前离线。正在显示本地缓存，恢复网络后会自动同步。")
                        .font(k.ty.small)
                        .color(k.c.warning.fg)
                        .wrap(),
                )
        } else {
            el().h(0.0)
        })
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
                .radius(16.0)
                .fill(k.c.layer_01)
                .child(text("每日推荐").font(k.ty.body_medium).color(k.c.text_strong))
                .child(
                    text("登录后同步你的推荐。已缓存的文章可以离线阅读。")
                        .font(k.ty.small)
                        .color(k.c.text_weak)
                        .wrap(),
                )
                .child(text("用户名").font(k.ty.small_medium).color(k.c.text_strong))
                .child(
                    TextInput::new(&s.username)
                        .label("用户名")
                        .placeholder("用户名")
                        .width(None)
                        .on_edit(|s: &mut AppState| &mut s.username)
                        .build(k),
                )
                .child(text("口令").font(k.ty.small_medium).color(k.c.text_strong))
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
                    .font(k.ty.small)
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
    })
    .build(k);

    let mut source_labels = vec!["全部来源".to_string()];
    let mut sources = Vec::new();
    for it in &s.items {
        if !it.source.is_empty() && !sources.iter().any(|x| x == &it.source) {
            sources.push(it.source.clone());
        }
    }
    sources.sort();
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
                .gap(8.0)
                .px(20.0)
                .py(8.0)
                .child(
                    row()
                        .gap(10.0)
                        .items_center()
                        .child(filters)
                        .child(
                            TextInput::new(&s.search)
                                .label("搜索")
                                .placeholder("搜索标题、摘要和已缓存正文")
                                .width(Some(280.0))
                                .on_edit(|s: &mut AppState| &mut s.search)
                                .build(k),
                        )
                        .child(
                            text(format!("{count} 篇"))
                                .font(k.ty.small)
                                .color(k.c.text_muted),
                        ),
                )
                .child(chip_row(k, "来源", &source_labels, source_idx, move |s, i| {
                    s.source = if i == 0 {
                        String::new()
                    } else {
                        source_labels_for(s).get(i - 1).cloned().unwrap_or_default()
                    };
                }))
                .child(category_row(s, k, &cats)),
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
                            128.0,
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

fn chip_row(
    k: &Kit,
    _title: &str,
    labels: &[String],
    selected: usize,
    pick: impl Fn(&mut AppState, usize) + Clone + 'static,
) -> El {
    let mut row_el = row().gap(6.0).items_center().flex_wrap();
    for (i, label) in labels.iter().enumerate() {
        let pick = pick.clone();
        row_el = row_el.child(
            Button::new(label.clone())
                .variant(if i == selected {
                    ButtonVariant::Neutral
                } else {
                    ButtonVariant::Ghost
                })
                .on_press(move |s: &mut AppState| pick(s, i))
                .build(k),
        );
    }
    row_el
}

fn category_row(s: &AppState, k: &Kit, cats: &[String]) -> El {
    let mut labels = vec!["全部分类".to_string()];
    labels.extend(cats.iter().cloned());
    let selected = if s.category.is_empty() {
        0
    } else {
        cats.iter().position(|c| c == &s.category).map(|i| i + 1).unwrap_or(0)
    };
    let cats = cats.to_vec();
    chip_row(k, "分类", &labels, selected, move |s, i| {
        s.category = if i == 0 {
            String::new()
        } else {
            cats.get(i - 1).cloned().unwrap_or_default()
        };
    })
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
    let topic = item
        .topic_ids
        .first()
        .cloned()
        .or_else(|| {
            s.topics
                .iter()
                .find(|t| t.items.iter().any(|id| id == &item.id))
                .map(|t| t.title.clone())
        })
        .unwrap_or_default();
    let open_id = item.id.clone();
    let poster = poster_el(s, item, &k);
    row()
        .key(format!("feed-{}", item.id))
        .w_full()
        .gap(12.0)
        .px(20.0)
        .py(10.0)
        .items_center()
        .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &open_id, tx))
        .child(poster)
        .child(
            col()
                .grow(1.0)
                .min_h(0.0)
                .gap(4.0)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(
                            text(item.title.clone())
                                .font(k.ty.body_medium)
                                .color(if read { k.c.text_weak } else { k.c.text_strong })
                                .shrink()
                                .truncate(),
                        )
                        .child(if read {
                            Badge::new("已读").variant(BadgeVariant::Subtle).build(&k).self_start()
                        } else {
                            Badge::new("未读").variant(BadgeVariant::Accent).build(&k).self_start()
                        })
                        .child(if bookmarked {
                            Badge::new("书签").variant(BadgeVariant::Neutral).build(&k).self_start()
                        } else {
                            el().w(0.0)
                        }),
                )
                .child(
                    text(format!("{} · {} · {}", item.source, item.date, item.category))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .truncate(),
                )
                .child(
                    text(item.takeaway.clone())
                        .font(k.ty.small)
                        .color(k.c.text_weak)
                        .wrap()
                        .max_lines(2),
                )
                .child(if topic.is_empty() {
                    el().h(0.0)
                } else {
                    Badge::new(topic).variant(BadgeVariant::Subtle).build(&k).self_start()
                }),
        )
}

fn poster_el(s: &AppState, item: &Item, k: &Kit) -> El {
    let key = if s.demo {
        format!("demo://poster/{}", item.id)
    } else {
        item.media_path()
            .map(|p| absolute_url(&s.server, p))
            .unwrap_or_default()
    };
    if let Some(img) = s.images.get(&key) {
        el()
            .size(92.0, 64.0)
            .radius(8.0)
            .clip_rounded(8.0)
            .pixels_fit(img.pixels(), SurfaceFit::Fill)
    } else {
        let ch = item.title.chars().next().unwrap_or('读');
        col()
            .size(92.0, 64.0)
            .radius(8.0)
            .fill(k.c.bg_accent)
            .center()
            .child(text(ch.to_string()).font(k.ty.body_medium).color(k.c.submit_fg))
    }
}

fn reader_view(s: &AppState, k: &Kit) -> El {
    let item = s.items.iter().find(|it| it.id == s.open_id);
    let title = item.map(|it| it.title.clone()).unwrap_or_else(|| "文章".into());
    let tab = if s.reader_tab == 0 { "中文摘要" } else { "原文·译文" };
    let body = s
        .docs
        .get(&(s.open_id.clone(), tab.into()))
        .cloned()
        .or_else(|| item.map(|it| it.takeaway.clone()))
        .unwrap_or_else(|| "这篇还没有缓存正文。联网后打开即可下载。".into());
    let url = item.map(|it| it.url.clone()).unwrap_or_default();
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
            col()
                .gap(8.0)
                .px(24.0)
                .py(8.0)
                .child(
                    row().child(
                        Button::new("返回列表")
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut AppState| {
                                persist_progress(s);
                                s.page = Page::Feed;
                            })
                            .build(k),
                    ),
                )
                .child(text(title).font(k.ty.body_medium).color(k.c.text_strong).wrap())
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(
                            SegmentedControl::new(&["中文摘要", "原文·译文"], Some(s.reader_tab))
                                .key("reader-tabs")
                                .width(Some(240.0))
                                .on_pick(|s: &mut AppState, i, _| s.reader_tab = i)
                                .build(k),
                        )
                        .child(
                            Button::new(if read { "标为未读" } else { "标为已读" })
                                .variant(ButtonVariant::Neutral)
                                .on_press(|s: &mut AppState| toggle_read(s))
                                .build(k),
                        )
                        .child(
                            Button::new(if bookmarked { "取消书签" } else { "加入书签" })
                                .variant(ButtonVariant::Neutral)
                                .on_press(|s: &mut AppState| toggle_bookmark(s))
                                .build(k),
                        )
                        .child(
                            Button::new("原网页")
                                .variant(ButtonVariant::Ghost)
                                .on_press(move |_s: &mut AppState| open_external(&url))
                                .build(k),
                        ),
                ),
        )
        .child(
            col()
                .key("reader-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(24.0)
                .scroll(ScrollSpec::default())
                .on_scroll_offset_state(|s: &mut AppState, pos: ScrollPos, tx: &mut Tx| {
                    if let Some(y) = s.restore_y.take() {
                        tx.scroll_to_y("reader-scroll", y);
                    }
                    s.scroll_y = pos.offset[1];
                    s.scroll_d = pos.max[1].max(pos.drawn[1]);
                })
                .child(
                    Markdown::new(body)
                        .key(format!("md-{}-{}", s.open_id, s.reader_tab))
                        .selectable(true)
                        .windowed(true)
                        .missing_image(MissingImage::AltText)
                        .images(|src| md_images().lock().ok().and_then(|m| m.get(src).cloned()))
                        .on_link(|_s: &mut AppState, url| open_external(url))
                        .build(k),
                ),
        )
}

fn topics_view(s: &AppState, k: &Kit) -> El {
    let mut list = col().w_full().gap(8.0).padding(20.0);
    if s.topics.is_empty() {
        list = list.child(text("还没有主题。同步之后会出现在这里。").font(k.ty.body).color(k.c.text_weak));
    }
    for topic in &s.topics {
        let id = topic.id.clone();
        list = list.child(
            col()
                .key(format!("topic-{}", topic.id))
                .w_full()
                .gap(4.0)
                .padding(14.0)
                .radius(12.0)
                .fill(k.c.layer_01)
                .on_press(move |s: &mut AppState| {
                    s.open_topic = id.clone();
                    s.page = Page::Topic;
                })
                .child(text(topic.title.clone()).font(k.ty.body_medium).color(k.c.text_strong).wrap())
                .child(text(topic.updated.clone()).font(k.ty.small).color(k.c.text_muted))
                .child(
                    text(topic.narrative.clone())
                        .font(k.ty.small)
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
                .child(list),
        )
}

fn topic_detail(s: &AppState, k: &Kit) -> El {
    let topic = s.topics.iter().find(|t| t.id == s.open_topic);
    let title = topic.map(|t| t.title.clone()).unwrap_or_else(|| "主题".into());
    let narrative = topic.map(|t| t.narrative.clone()).unwrap_or_default();
    let ids = topic.map(|t| t.items.clone()).unwrap_or_default();
    let mut timeline = col().gap(8.0).w_full();
    if ids.is_empty() {
        timeline = timeline.child(
            text("这个主题还没有关联文章。")
                .font(k.ty.small)
                .color(k.c.text_muted),
        );
    }
    for id in ids {
        if let Some(item) = s.items.iter().find(|it| it.id == id) {
            let open_id = item.id.clone();
            timeline = timeline.child(
                col()
                    .key(format!("tl-{}", item.id))
                    .w_full()
                    .gap(2.0)
                    .padding(12.0)
                    .radius(10.0)
                    .fill(k.c.layer_01)
                    .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &open_id, tx))
                    .child(text(item.date.clone()).font(k.ty.small).color(k.c.text_muted))
                    .child(text(item.title.clone()).font(k.ty.body_medium).color(k.c.text_strong).wrap())
                    .child(text(item.source.clone()).font(k.ty.small).color(k.c.text_weak)),
            );
        }
    }
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            row().px(24.0).child(
                Button::new("返回主题")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppState| s.page = Page::Topics)
                    .build(k),
            ),
        )
        .child(
            col()
                .key("topic-scroll")
                .grow(1.0)
                .min_h(0.0)
                .px(24.0)
                .scroll(ScrollSpec::default())
                .child(
                    col()
                        .gap(12.0)
                        .py(8.0)
                        .child(text(title).font(k.ty.body_medium).color(k.c.text_strong).wrap())
                        .child(
                            Markdown::new(narrative)
                                .key(format!("topic-md-{}", s.open_topic))
                                .selectable(true)
                                .on_link(|_s: &mut AppState, url| open_external(url))
                                .build(k),
                        )
                        .child(text("相关文章").font(k.ty.small_medium).color(k.c.text_strong))
                        .child(timeline),
                ),
        )
}

fn todo_view(s: &AppState, k: &Kit) -> El {
    let mut list = col().w_full().gap(8.0).padding(20.0);
    let live: Vec<&TodoItem> = s.todos.iter().filter(|t| !t.deleted).collect();
    if live.is_empty() {
        list = list.child(text("还没有书签。在文章里点「加入书签」。").font(k.ty.body).color(k.c.text_weak).wrap());
    }
    for todo in live {
        let id = todo.id.clone();
        let feed = if todo.feed_id.is_empty() { todo.id.clone() } else { todo.feed_id.clone() };
        list = list.child(
            row()
                .key(format!("todo-{}", todo.id))
                .w_full()
                .gap(8.0)
                .items_center()
                .padding(12.0)
                .radius(10.0)
                .fill(k.c.layer_01)
                .child(
                    col()
                        .grow(1.0)
                        .gap(2.0)
                        .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &feed, tx))
                        .child(text(todo.title.clone()).font(k.ty.body_medium).color(k.c.text_strong).wrap())
                        .child(text(format!("{} · {}", todo.date, todo.status)).font(k.ty.small).color(k.c.text_muted)),
                )
                .child(
                    Button::new("移除")
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |s: &mut AppState| remove_bookmark(s, &id))
                        .build(k),
                ),
        );
    }
    col()
        .grow(1.0)
        .min_h(0.0)
        .child(col().key("todo-scroll").grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(list))
}

fn settings_view(s: &AppState, k: &Kit) -> El {
    let usage = format_bytes(s.image_usage);
    let cap = format_bytes(s.image_max);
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
                        .gap(12.0)
                        .padding(24.0)
                        .child(text("设置").font(k.ty.body_medium).color(k.c.text_strong))
                        .child(text("服务器").font(k.ty.small_medium).color(k.c.text_strong))
                        .child(
                            TextInput::new(&s.server_edit)
                                .label("服务器")
                                .width(None)
                                .on_edit(|s: &mut AppState| &mut s.server_edit)
                                .build(k),
                        )
                        .child(
                            row()
                                .gap(8.0)
                                .child(
                                    Button::new("使用主站")
                                        .variant(ButtonVariant::Neutral)
                                        .on_press(|s: &mut AppState| {
                                            s.server_edit = TextEdit::new(DEFAULT_SERVER);
                                        })
                                        .build(k),
                                )
                                .child(
                                    Button::new("使用镜像")
                                        .variant(ButtonVariant::Neutral)
                                        .on_press(|s: &mut AppState| {
                                            s.server_edit = TextEdit::new(MIRROR_SERVER);
                                        })
                                        .build(k),
                                )
                                .child(
                                    Button::new("保存服务器")
                                        .variant(ButtonVariant::Contrast)
                                        .on_press(|s: &mut AppState| save_server(s))
                                        .build(k),
                                ),
                        )
                        .child(
                            Switch::new(s.dark)
                                .label("深色外观")
                                .on_toggle_tx(|s: &mut AppState, tx: &mut Tx| {
                                    s.dark = !s.dark;
                                    tx.set_color_scheme(if s.dark { ColorScheme::Dark } else { ColorScheme::Light });
                                })
                                .build(k),
                        )
                        .child(text(format!("图片缓存 {usage} / {cap}")).font(k.ty.small).color(k.c.text_weak))
                        .child(text("图片缓存上限（MB）").font(k.ty.small_medium).color(k.c.text_strong))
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
                                        .on_press(|s: &mut AppState| save_image_max(s))
                                        .build(k),
                                ),
                        )
                        .child(
                            row().child(
                                Button::new("清除图片缓存")
                                    .variant(ButtonVariant::Neutral)
                                    .on_press(|s: &mut AppState| clear_images(s))
                                    .build(k),
                            ),
                        )
                        .child(text("预缓存最近文章和书签").font(k.ty.small_medium).color(k.c.text_strong))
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
                                    .on_press(|s: &mut AppState| {
                                        if let Ok(n) = s.precache_edit.text.trim().parse::<u32>() {
                                            s.precache_n = n.clamp(1, 200);
                                        }
                                        start_sync(s, true);
                                    })
                                    .build(k),
                            ),
                        )
                        .child(
                            row().child(
                                Button::new("退出登录")
                                    .variant(ButtonVariant::Danger)
                                    .on_press(|s: &mut AppState| start_logout(s))
                                    .build(k),
                            ),
                        ),
                ),
        )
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
    let unread = !s.read.get(id).map(|r| r.read).unwrap_or(false);
    if unread {
        set_read_local(s, id, true, "auto");
    }
    if let Ok(db) = Db::open(&s.home) {
        if let Ok(map) = db.load_progress() {
            if let Some(rec) = map.get(id) {
                s.restore_y = Some(rec.t as f32);
                tx.scroll_to_y("reader-scroll", rec.t as f32);
            }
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

fn toggle_read(s: &mut AppState) {
    let id = s.open_id.clone();
    if id.is_empty() {
        return;
    }
    let next = !s.read.get(&id).map(|r| r.read).unwrap_or(false);
    set_read_local(s, &id, next, "manual");
}

fn toggle_bookmark(s: &mut AppState) {
    let id = s.open_id.clone();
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
    let t = s.scroll_y.round().clamp(0.0, 1_000_000.0) as i64;
    let d = s.scroll_d.round().clamp(0.0, 1_000_000.0) as i64;
    if let Ok(db) = Db::open(&s.home) {
        let _ = db.set_progress(&s.open_id, t, d);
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
        ],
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
}
