//! The feed computes one immutable row list per render. Virtual rows and
//! cover prefetch use that same list, without re-running search or grouping.
use super::*;
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

#[derive(Default)]
pub(super) struct Search {
    generation: Arc<AtomicU64>,
    pub pending: bool,
    hits: Option<(String, HashSet<String>)>,
}

pub(super) fn search_changed(s: &mut AppState) {
    let generation = s.search_results.generation.clone();
    let token = generation.fetch_add(1, Ordering::Relaxed) + 1;
    s.search_results.hits = None;
    s.search_results.pending = false;
    let query = s.search.text.trim().to_lowercase();
    if s.demo || query.is_empty() {
        ensure_selection(s);
        return;
    }
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let home = s.home.clone();
    s.search_results.pending = true;
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(120));
        if generation.load(Ordering::Relaxed) != token {
            return;
        }
        let found = Db::open(&home).and_then(|db| db.search_ids(&query));
        handle.update(move |s, _| {
            if s.home != home
                || !s.signed_in
                || !Arc::ptr_eq(&s.search_results.generation, &generation)
                || generation.load(Ordering::Relaxed) != token
            {
                return;
            }
            s.search_results.pending = false;
            match found {
                Ok(ids) => s.search_results.hits = Some((query, ids.into_iter().collect())),
                Err(_) => {
                    s.toast = "全文检索暂时不可用，已搜索本地标题和摘要".into();
                    s.toast_until = now_ms() + 3000;
                }
            }
            ensure_selection(s);
        });
    });
}

pub(super) fn visible_ids(s: &AppState) -> Vec<String> {
    let q = s.search.text.trim().to_lowercase();
    let hits = s
        .search_results
        .hits
        .as_ref()
        .filter(|(query, _)| query == &q);
    let bookmarked: HashSet<&str> = if s.filter == Filter::Bookmarked {
        s.todos
            .iter()
            .filter(|t| !t.deleted)
            .flat_map(|t| [canonical(s, &t.id), canonical(s, &t.feed_id)])
            .collect()
    } else {
        HashSet::new()
    };
    s.items
        .iter()
        .filter(|it| {
            if !s.source.is_empty() && it.source != s.source
                || !s.category.is_empty() && it.category != s.category
                || !crate::labels::kind_matches(&it.kind, &s.kind)
                || s.filter == Filter::Bookmarked && !bookmarked.contains(it.id.as_str())
                || s.filter == Filter::Unread
                    && q.is_empty()
                    && s.read.get(&it.id).is_some_and(|r| r.read)
                || s.deep_only && !it.deep_dive
            {
                return false;
            }
            if q.is_empty() {
                return true;
            }
            if let Some((_, found)) = hits {
                return found.contains(&it.id);
            }
            let mut blob = it.search_blob_with_label(&crate::labels::source_label(&it.source));
            blob.push(' ');
            blob.push_str(&it.source.to_lowercase());
            if s.demo {
                for ((id, _), body) in &s.docs {
                    if id == &it.id {
                        blob.push(' ');
                        blob.push_str(&body.to_lowercase());
                    }
                }
            }
            q.split_whitespace().all(|t| blob.contains(t))
        })
        .map(|it| it.id.clone())
        .collect()
}

pub(super) fn accent(k: &Kit) -> Color {
    rune::hex(if k.dark { "#ee998b" } else { "#aa2931" }).unwrap_or(k.c.text_accent)
}

pub(super) fn heading_font(px: f32) -> TextStyle {
    TextStyle::new(px, 650.0).family(FONTS.heading).lh(px * 1.38)
}

fn header(s: &AppState, k: &Kit) -> El {
    let search = row()
        .key("feed-search")
        .w(0.0)
        .grow(1.0)
        .max_w(660.0)
        .items_center()
        .child(
            el().w(0.0).grow(1.0).child(
                TextInput::new(&s.search)
                    .label("搜索")
                    .placeholder("搜索标题、摘要、标签和正文")
                    .leading_icon(&glyphs::SEARCH)
                    .width(None)
                    .on_edit(|s: &mut AppState| &mut s.search)
                    .on_change(|s: &mut AppState, tx| {
                        reading::park_reader(s);
                        s.page = Page::Feed;
                        search_changed(s);
                        tx.scroll_to_instant("feed-scroll", 0.0, 0.0);
                    })
                    .on_submit(|s: &mut AppState, tx| {
                        reading::park_reader(s);
                        s.page = Page::Feed;
                        ensure_selection(s);
                        tx.blur();
                    })
                    .build(k),
            ),
        )
        .child(if s.search.text.is_empty() {
            el().w(0.0)
        } else {
            Button::new("清除")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut AppState| {
                    s.search = TextEdit::default();
                    search_changed(s);
                })
                .build(k)
        });
    row()
        .w_full()
        .h(56.0)
        .px(20.0)
        .gap(14.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], hairline(s, k))
        .child(
            row()
                .gap(8.0)
                .items_center()
                .w(155.0)
                .on_press(|s: &mut AppState| go(s, Page::Feed, ""))
                .child(app_icon_el(s))
                .child(
                    text("每日推荐")
                        .font(heading_font(21.0).tracking(1.0))
                        .color(k.c.text_strong),
                ),
        )
        .child(row().w(0.0).grow(1.0).items_center().child(search))
        .child(if s.reader_parked && s.page != Page::Reader {
            Button::new("继续阅读")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .shortcut("U")
                .on_press(|s: &mut AppState, tx: &mut Tx| {
                    reading::resume_reader(s, tx);
                })
                .build(k)
        } else {
            el().w(0.0)
        })
        .child(
            row().gap(6.0).items_center().child(status_dot(s, k)).child(
                text(link_label(s))
                    .font(meta_style())
                    .color(k.c.text_weak)
                    .truncate()
                    .max_w(145.0),
            ),
        )
        .child(
            Button::new("快捷键")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .leading(icon(&glyphs::KEYBOARD, 15.0).color(k.c.icon_muted))
                .on_press(|s: &mut AppState| s.shortcuts_open = true)
                .build(k),
        )
        .child(
            Button::new(if s.dark { "浅色" } else { "深色" })
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(toggle_theme)
                .build(k),
        )
        .child(
            Button::new("同步")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .disabled(s.syncing || s.jobs.uploading)
                .on_press(|s: &mut AppState| start_sync(s, true))
                .build(k),
        )
}

fn go(s: &mut AppState, page: Page, kind: &str) {
    if s.page == Page::Reader {
        reading::park_reader(s);
    }
    s.page = page;
    s.shortcuts_open = false;
    if page == Page::Feed {
        s.kind = kind.to_owned();
        s.source.clear();
        s.category.clear();
        s.deep_only = false;
        ensure_selection(s);
    } else if page == Page::Creator {
        refresh_creator(s);
        cache_creator_images(s);
    }
}

fn sidebar(s: &AppState, k: &Kit) -> El {
    let current = if s.page == Page::Reader {
        s.reading.origin
    } else {
        s.page
    };
    let mut nav = col()
        .w(72.0)
        .h_full()
        .pt(9.0)
        .gap(2.0)
        .border_sides([0.0, 1.0, 0.0, 0.0], hairline(s, k));
    for (label, page, kind) in [
        ("推荐", Page::Feed, ""),
        ("视频", Page::Feed, "video"),
        ("播客", Page::Feed, "podcast"),
        ("文章", Page::Feed, "article"),
        ("帖子", Page::Feed, "post"),
        ("在追", Page::Feed, "series"),
        ("读书", Page::Feed, "book"),
        ("专题", Page::Topics, ""),
        ("观点", Page::Opinions, ""),
        ("待办", Page::Todo, ""),
        ("已读", Page::Done, ""),
        ("创作", Page::Creator, ""),
        ("设置", Page::Settings, ""),
    ] {
        if page == Page::Creator && (s.creator_forbidden || !s.role.eq_ignore_ascii_case("admin")) {
            continue;
        }
        let active = (current == page && (page != Page::Feed || s.kind == kind))
            || current == Page::Topic && page == Page::Topics;
        nav = nav.child(
            col()
                .key(format!("nav-{label}"))
                .w_full()
                .h(39.0)
                .px(7.0)
                .hover_fill(k.c.hover)
                .focusable(true)
                .focus_ring(1.0, 0.0, k.c.border_focus)
                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                    go(s, page, kind);
                    if page == Page::Feed {
                        tx.scroll_to_instant("feed-scroll", 0.0, 0.0);
                    }
                })
                .child(
                    col()
                        .w_full()
                        .h_full()
                        .center()
                        .border_sides(
                            [0.0, 0.0, 2.0, 0.0],
                            if active {
                                accent(k)
                            } else {
                                Color::TRANSPARENT
                            },
                        )
                        .child(
                            text(label)
                                .font(
                                    TextStyle::new(13.0, if active { 700.0 } else { 450.0 })
                                        .lh(19.0),
                                )
                                .color(if active {
                                    k.c.text_strong
                                } else {
                                    k.c.text_weak
                                }),
                        ),
                ),
        );
    }
    nav
}

pub(super) fn shell(s: &AppState, k: &Kit) -> El {
    col()
        .w_full()
        .h_full()
        .key_layer(|s: &mut AppState, ev: &KeyEvent, tx: &mut Tx| {
            if s.page == Page::Reader
                && matches!(ev.key, Key::Tab)
                && !ev.mods.shift
                && !tx.text_focused()
                && !s.composer_open
                && s.pending_external.is_none()
                && !s.shortcuts_open
                && s.lightbox.is_none()
            {
                let n = reader_tab_keys(s).len().max(1);
                return switch_reader_tab(s, (s.reader_tab + 1) % n, tx);
            }
            false
        })
        .child(header(s, k))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(sidebar(s, k))
                .child(
                    col()
                        .w(0.0)
                        .grow(1.0)
                        .h_full()
                        .min_h(0.0)
                        .child(if s.link == Link::Offline {
                            row().w_full().px(22.0).py(6.0).fill(k.c.warning.bg).child(
                                text("正在离线阅读，联网后会自动同步。")
                                    .font(meta_style())
                                    .color(k.c.warning.fg),
                            )
                        } else {
                            el().h(0.0)
                        })
                        .child(page_body(s, k)),
                ),
        )
}

pub(super) fn tab(k: &Kit, label: &str, count: Option<usize>, active: bool) -> El {
    let ink = if active { accent(k) } else { k.c.text_weak };
    let mut link = row()
        .h(35.0)
        .px(3.0)
        .items_center()
        .gap(5.0)
        .hover_fill(k.c.hover)
        .border_sides(
            [0.0, 0.0, 2.0, 0.0],
            if active { ink } else { Color::TRANSPARENT },
        )
        .child(
            text(label.to_owned())
                .font(TextStyle::new(13.0, if active { 650.0 } else { 510.0 }))
                .color(ink),
        );
    if let Some(n) = count {
        link = link.child(text(n.to_string()).font(meta_style()).color(k.c.text_muted));
    }
    link
}

fn feed_tabs(s: &AppState, k: &Kit) -> El {
    let mut row_el = row()
        .w_full()
        .gap(17.0)
        .h(37.0)
        .scroll_x()
        .px(22.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], hairline(s, k));
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut total = 0;
    let mut deep = 0;
    for item in &s.items {
        if crate::labels::kind_matches(&item.kind, &s.kind) {
            total += 1;
            deep += usize::from(item.deep_dive);
            if !item.source.is_empty() {
                *counts.entry(&item.source).or_default() += 1;
            }
        }
    }
    row_el = row_el.child(
        tab(k, "全部", Some(total), s.source.is_empty() && !s.deep_only).on_press(
            |s: &mut AppState, tx: &mut Tx| {
                s.source.clear();
                s.deep_only = false;
                ensure_selection(s);
                tx.scroll_to_instant("feed-scroll", 0.0, 0.0);
            },
        ),
    );
    row_el = row_el.child(tab(k, "已深挖", Some(deep), s.deep_only).on_press(
        |s: &mut AppState, tx: &mut Tx| {
            s.source.clear();
            s.deep_only = !s.deep_only;
            ensure_selection(s);
            tx.scroll_to_instant("feed-scroll", 0.0, 0.0);
        },
    ));
    let mut sources: Vec<_> = counts.into_iter().collect();
    sources.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    for (key, n) in sources {
        let label = crate::labels::source_label(key);
        let source = key.to_owned();
        row_el = row_el.child(tab(k, &label, Some(n), s.source == source).on_press(
            move |s: &mut AppState, tx: &mut Tx| {
                s.source = source.clone();
                s.deep_only = false;
                ensure_selection(s);
                tx.scroll_to_instant("feed-scroll", 0.0, 0.0);
            },
        ));
    }
    row_el
}

fn set_filter(s: &mut AppState, filter: Filter) {
    s.filter = filter;
    if filter != Filter::Bookmarked {
        s.hide_read = filter == Filter::Unread;
        if !s.demo {
            if let Ok(db) = Db::open(&s.home) {
                let _ = db.set_meta("hide_read", if s.hide_read { "1" } else { "0" });
            }
        }
    }
    ensure_selection(s);
}

fn feed_heading(s: &AppState, k: &Kit, ids: &[String]) -> El {
    let searching = !s.search.text.trim().is_empty();
    let heading = if searching {
        "搜索结果"
    } else if s.kind.is_empty() {
        if s.filter == Filter::Bookmarked {
            "我的书签"
        } else {
            "推荐阅读"
        }
    } else {
        crate::labels::kind_label(&s.kind)
    };
    let mut line = row()
        .w_full()
        .h(56.0)
        .items_center()
        .px(24.0)
        .gap(15.0)
        .child(text(heading).font(heading_font(20.0)).color(k.c.text_strong))
        .child(
            text(if s.search_results.pending {
                "检索中…".into()
            } else {
                let latest = s
                    .items
                    .iter()
                    .map(|it| it.date.as_str())
                    .max()
                    .unwrap_or("");
                if !searching
                    && s.kind.is_empty()
                    && s.source.is_empty()
                    && !s.deep_only
                    && !latest.is_empty()
                    && s.filter != Filter::Bookmarked
                {
                    format!("{} 篇   ·   更新至 {latest}", ids.len())
                } else {
                    format!("{} 篇", ids.len())
                }
            })
            .font(meta_style())
            .color(k.c.text_muted),
        )
        .child(el().grow(1.0));
    if ids.len() > 1 {
        let choices = ids.to_vec();
        line = line.child(
            Button::new("随缘翻一篇")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                    let i = now_ms().unsigned_abs() as usize % choices.len();
                    open_article(s, &choices[i], tx);
                })
                .build(k),
        );
    }
    for (label, filter) in [
        ("全部内容", Filter::All),
        ("未读", Filter::Unread),
        ("书签", Filter::Bookmarked),
    ] {
        if searching && filter == Filter::Unread {
            continue;
        }
        let active = if searching && filter == Filter::All {
            s.filter != Filter::Bookmarked
        } else {
            s.filter == filter
        };
        line = line.child(tab(k, label, None, active).on_press(
            move |s: &mut AppState, tx: &mut Tx| {
                set_filter(s, filter);
                tx.scroll_to_instant("feed-scroll", 0.0, 0.0);
            },
        ));
    }
    line
}

fn resume(s: &AppState, k: &Kit) -> El {
    let Some(item) = item_by_id(s, &s.reading.resume_id).filter(|_| {
        s.search.text.is_empty()
            && s.kind.is_empty()
            && s.source.is_empty()
            && !s.deep_only
            && s.filter != Filter::Bookmarked
    }) else {
        return el().h(0.0);
    };
    let id = item.id.clone();
    row().w_full().px(24.0).pb(9.0).child(
        row()
            .w_full()
            .items_center()
            .gap(12.0)
            .px(12.0)
            .py(9.0)
            .fill(k.alpha(k.c.text_strong, 0.045))
            .hover_fill(k.c.hover)
            .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &id, tx))
            .child(text("继续上次阅读").font(meta_style()).color(accent(k)))
            .child(
                text(item.title.clone())
                    .font(heading_font(14.0))
                    .color(k.c.text_strong)
                    .truncate()
                    .grow(1.0),
            )
            .child(
                text(format!("读到 {}%", s.reading.resume_pct))
                    .font(meta_style())
                    .color(k.c.text_weak),
            ),
    )
}

pub(super) fn feed_view(s: &AppState, k: &Kit) -> El {
    let ids = visible_ids(s);
    let mut body = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(feed_tabs(s, k))
        .child(feed_heading(s, k, &ids))
        .child(resume(s, k));
    if ids.is_empty() {
        let busy = s.search_results.pending || s.syncing && s.items.is_empty();
        let msg = if busy {
            "正在加载…"
        } else if s.items.is_empty() {
            "还没有本地推荐，联网后可同步内容"
        } else if !s.search.text.is_empty() {
            "没有匹配的内容"
        } else if s.filter == Filter::Bookmarked {
            "还没有符合条件的书签"
        } else if s.filter == Filter::Unread {
            "这里的内容已读完"
        } else {
            "这个分类暂时没有内容"
        };
        let mut empty = col()
            .on_mount(|s: &mut AppState, _| warm_posters(s, Vec::new()))
            .w_full()
            .grow(1.0)
            .center()
            .gap(14.0)
            .child(text(msg).font(heading_font(19.0)).color(k.c.text_weak));
        if !busy {
            empty = empty.child(
                Button::new(if s.items.is_empty() {
                    "重新同步"
                } else {
                    "查看全部推荐"
                })
                .on_press(|s: &mut AppState| {
                    if s.items.is_empty() {
                        start_sync(s, true);
                        return;
                    }
                    s.search = TextEdit::default();
                    search_changed(s);
                    go(s, Page::Feed, "");
                    set_filter(s, Filter::All);
                })
                .build(k),
            );
        }
        return body.child(empty);
    }
    let entries = Rc::new(feed_entries(s, &ids));
    let keys = entries.clone();
    let viewport = entries.clone();
    body = body.child(
        col()
            .key("feed-scroll")
            .on_scroll_offset_state(|s: &mut AppState, pos, tx| {
                s.posters.scroll_y = pos.offset[1];
                tx.live_only();
            })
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
                        entries.len().div_ceil(2),
                        172.0,
                        move |_: &AppState, i| posters::row_key(&keys, i).into(),
                        move |s: &AppState, i| {
                            let k = kit_of(s);
                            let mut line = row().w_full().px(24.0).gap(30.0).items_stretch();
                            for entry in [entries.get(i * 2), entries.get(i * 2 + 1)] {
                                let cell = match entry {
                                    Some(FeedEntry::Item(id)) => card(s, &k, id),
                                    Some(FeedEntry::Topic { id, items }) => {
                                        topic_card(s, &k, id, items)
                                    }
                                    None => el(),
                                };
                                line = line.child(cell.w(0.0).grow(1.0));
                            }
                            line
                        },
                    )
                    .on_visible_rows(move |s: &mut AppState, range| {
                        let ids = viewport
                            .iter()
                            .skip(range.start * 2)
                            .take(range.len() * 2 + 12)
                            .filter_map(|entry| match entry {
                                FeedEntry::Item(id) => Some(id.clone()),
                                _ => None,
                            })
                            .collect();
                        warm_posters(s, ids);
                        false
                    }),
            ),
    );
    body
}

fn topic_card(s: &AppState, k: &Kit, id: &str, ids: &[String]) -> El {
    let topic = s.topics.iter().find(|t| t.id == id);
    let title = topic.map(|t| t.title.as_str()).unwrap_or("专题");
    let open = id.to_string();
    let mut group = col()
        .key(format!("feed-topic-{id}"))
        .gap(6.0)
        .py(14.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], hairline(s, k))
        .child(
            col()
                .w_full()
                .gap(4.0)
                .hover_fill(k.c.hover)
                .on_press(move |s: &mut AppState| {
                    s.open_topic = open.clone();
                    s.page = Page::Topic;
                })
                .child(
                    text(format!("专题  ·  {} 篇", ids.len()))
                        .font(meta_style())
                        .color(accent(k)),
                )
                .child(
                    text(title.to_owned())
                        .font(heading_font(18.0))
                        .color(k.c.text_strong)
                        .wrap()
                        .max_lines(2),
                ),
        );
    let selected = ids.iter().position(|id| id == &s.selected_id).unwrap_or(0);
    for id in ids.iter().skip(selected.saturating_sub(2)).take(3) {
        if let Some(item) = item_by_id(s, id) {
            let open = id.clone();
            let hover = open.clone();
            group = group.child(
                text(format!(
                    "{}  {}",
                    if s.selected_id == *id { "›" } else { "·" },
                    item.title
                ))
                .key(format!("feed-{id}"))
                .on_hover_change(move |s: &mut AppState, inside, tx| {
                    caching::hint(s, &hover, inside, tx);
                    tx.live_only();
                })
                .font(body_style())
                .truncate()
                .w_full()
                .color(if s.selected_id == *id {
                    accent(k)
                } else {
                    k.c.text_weak
                })
                .hover_fill(k.c.hover)
                .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &open, tx)),
            );
        }
    }
    group
}

fn card(s: &AppState, k: &Kit, id: &str) -> El {
    let Some(item) = item_by_id(s, id) else {
        return el();
    };
    let read = s.read.get(id).is_some_and(|r| r.read);
    let saved = is_bookmarked(s, id);
    let selected = s.selected_id == id;
    let source = crate::labels::source_label(&item.source);
    let mut meta = vec![source.as_str()];
    if !item.author.is_empty() && !item.author.eq_ignore_ascii_case(&source) {
        meta.push(&item.author);
    }
    if !item.date.is_empty() {
        meta.push(&item.date);
    }
    let mut info = meta.join("  ·  ");
    if item.rt > 0 {
        info.push_str(&format!("  ·  {} 分钟", item.rt));
    }
    let mut lead = col()
        .w(0.0)
        .grow(1.0)
        .gap(5.0)
        .child(
            text(info)
                .font(TextStyle::new(11.5, 580.0).lh(16.0))
                .color(if read { k.c.text_muted } else { accent(k) })
                .truncate(),
        )
        .child(
            text(item.title.clone())
                .font(heading_font(17.5))
                .color(if read { k.c.text_weak } else { k.c.text_strong })
                .wrap()
                .max_lines(3),
        );
    if matches!(item.kind.as_str(), "video" | "podcast" | "series" | "book") {
        lead = lead.child(media_card_line(item, s, k));
    }
    if !item.takeaway.is_empty() {
        lead = lead.child(
            text(item.takeaway.clone())
                .font(TextStyle::new(13.0, 400.0).lh(20.0))
                .color(k.c.text_weak)
                .wrap()
                .max_lines(2),
        );
    }
    let open = id.to_owned();
    let hover = open.clone();
    let mut main = row()
        .w_full()
        .gap(14.0)
        .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &open, tx))
        .child(lead);
    if s.demo || item.media_path().is_some() {
        main = main.child(poster_el(s, item, k, 118.0, 80.0));
    }
    let creator = creator_mark(s, id);
    let badge = if let Some(mark) = creator {
        format!("创作 · {mark}")
    } else if item.comment_count() > 0 {
        format!("评论精选 {}", item.comment_count())
    } else if item.hn_points > 0 {
        format!("▲ {} · {} 评", item.hn_points, item.hn_comments)
    } else {
        crate::labels::kind_label(&item.kind).to_owned()
    };
    let mark_id = id.to_owned();
    let bookmark_id = mark_id.clone();
    let compose_id = mark_id.clone();
    let save_label = if saved { "取消收藏" } else { "收藏" };
    let badge_el = if creator.is_some() && can_create(s) {
        text(badge)
            .font(meta_style())
            .color(k.c.text_accent)
            .py(4.0)
            .px(2.0)
            .hover_fill(k.c.hover)
            .on_press(move |s: &mut AppState| open_composer_for(s, &compose_id))
    } else {
        text(badge).font(meta_style()).color(k.c.text_muted)
    };
    let mut actions = row()
        .w_full()
        .gap(6.0)
        .items_center()
        .child(badge_el)
        .child(el().grow(1.0))
        .child(
            text(if read { "标为未读" } else { "标为已读" })
                .font(meta_style())
                .color(k.c.text_weak)
                .py(5.0)
                .px(4.0)
                .hover_fill(k.c.hover)
                .on_press(move |s: &mut AppState| {
                    set_read_local(s, &mark_id, !read, "manual");
                    ensure_selection(s);
                }),
        )
        .child(
            rune_kit::IconButton::new(if saved {
                &glyphs::STAR_FILLED
            } else {
                &glyphs::STAR
            })
            .variant(rune_kit::IconButtonVariant::Ghost)
            .side(24.0)
            .label(save_label)
            .help(save_label)
            .on_press(move |s: &mut AppState| toggle_bookmark_id(s, &bookmark_id))
            .build(k),
        );
    if !item.url.is_empty() {
        let url = item.url.clone();
        let copy = url.clone();
        actions = actions
            .child(
                rune_kit::IconButton::new(&glyphs::COPY)
                    .variant(rune_kit::IconButtonVariant::Ghost)
                    .side(24.0)
                    .label("复制链接")
                    .help("复制链接")
                    .on_press(move |s: &mut AppState| copy_article_url(s, &copy))
                    .build(k),
            )
            .child(
                text("原文 ↗")
                    .font(meta_style())
                    .color(k.c.text_weak)
                    .py(5.0)
                    .px(4.0)
                    .hover_fill(k.c.hover)
                    .on_press(move |s: &mut AppState| request_open_external(s, &url, "原文")),
            );
    }
    col()
        .key(format!("feed-{id}"))
        .on_hover_change(move |s: &mut AppState, inside, tx| {
            caching::hint(s, &hover, inside, tx);
            tx.live_only();
        })
        .pt(14.0)
        .pb(8.0)
        .px(5.0)
        .gap(4.0)
        .border_sides(
            [1.0, 0.0, 0.0, 0.0],
            if selected { accent(k) } else { hairline(s, k) },
        )
        .fill(if selected {
            k.alpha(accent(k), 0.045)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(k.c.hover)
        .child(main)
        .child(el().grow(1.0))
        .child(actions)
}
