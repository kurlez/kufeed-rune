//! The displayed rows, keyboard selection and reader order share one mapping.
//! An opinion may link to a local article or have its own reader document.
use super::feed::{accent, heading_font, tab};
use super::*;
use std::rc::Rc;

struct Article {
    index: usize,
    id: String,
}

fn articles(s: &AppState) -> Vec<Article> {
    if s.page == Page::Done {
        return s
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| s.read.get(&item.id).is_some_and(|r| r.read))
            .map(|(index, item)| Article {
                index,
                id: item.id.clone(),
            })
            .collect();
    }
    // Reserve each opinion's own key. If several authors reference the same
    // article, only one can borrow its ID without trapping keyboard navigation.
    let mut local: HashSet<_> = s.items.iter().map(|item| item.id.as_str()).collect();
    for item in &s.people.items {
        local.remove(item.id.as_str());
    }
    s.people
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| s.people_topic.is_empty() || item.topics.contains(&s.people_topic))
        .filter(|(_, item)| s.people_person.is_empty() || item.person == s.people_person)
        .map(|(index, item)| {
            let feed = canonical(s, &crate::people::feed_id(item)).to_owned();
            let id = if !feed.is_empty() && local.remove(feed.as_str()) {
                feed
            } else {
                item.id.clone()
            };
            Article { index, id }
        })
        .collect()
}

pub(super) fn article_ids(s: &AppState) -> Vec<String> {
    articles(s).into_iter().map(|article| article.id).collect()
}

pub(super) fn mark_unread(s: &mut AppState, id: &str) {
    if s.selected_id == id {
        let ids = article_ids(s);
        if let Some(i) = ids.iter().position(|target| target == id) {
            s.selected_id = ids
                .get(i + 1)
                .or_else(|| ids[..i].last())
                .cloned()
                .unwrap_or_default();
        }
    }
    set_read_local(s, id, false, "manual");
}

fn empty(k: &Kit, label: &str) -> El {
    col().w_full().py(48.0).items_center().child(
        text(label.to_owned())
            .font(heading_font(17.0))
            .color(k.c.text_weak),
    )
}

fn heading(k: &Kit, title: &str, detail: String) -> El {
    row()
        .w_full()
        .px(24.0)
        .h(56.0)
        .gap(14.0)
        .items_center()
        .child(
            text(title.to_owned())
                .font(heading_font(20.0))
                .color(k.c.text_strong),
        )
        .child(
            text(detail)
                .font(meta_style())
                .color(k.c.text_muted)
                .truncate(),
        )
}

fn article_list(s: &AppState, entries: Vec<Article>) -> El {
    let (prefix, estimate) = if s.page == Page::Done {
        ("done", 108.0)
    } else {
        ("opinion", 126.0)
    };
    let selected = entries
        .iter()
        .position(|row| row.id == s.selected_id)
        .unwrap_or(0);
    let rows = Rc::new(entries);
    let keys = rows.clone();
    col()
        .key(format!("{prefix}-rows"))
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            rows.len(),
            estimate,
            move |_: &AppState, i| format!("{prefix}-{}", keys[i].id).into(),
            move |s: &AppState, i| article_row(s, &rows[i], i == selected),
        )
}

fn article_row(s: &AppState, entry: &Article, active: bool) -> El {
    let k = kit_of(s);
    let id = entry.id.clone();
    let (title, summary, author, kind, date, url) = if s.page == Page::Done {
        let item = &s.items[entry.index];
        (
            &item.title,
            &item.takeaway,
            crate::labels::source_label(&item.source),
            &item.author,
            &item.date,
            None,
        )
    } else {
        let item = &s.people.items[entry.index];
        let name = s
            .people
            .person(&item.person)
            .map(|p| &p.name)
            .unwrap_or(&item.person);
        (
            &item.title,
            &item.gist,
            name.clone(),
            &item.kind,
            &item.date,
            Some(&item.url),
        )
    };
    let meta = [author.as_str(), kind, date]
        .into_iter()
        .filter(|label| !label.is_empty())
        .collect::<Vec<_>>()
        .join("   ·   ");
    let mut header = row().w_full().gap(12.0).items_center().child(
        text(meta)
            .font(meta_style())
            .color(accent(&k))
            .truncate()
            .w(0.0)
            .grow(1.0),
    );
    let link = |label: &str| {
        text(label.to_owned())
            .font(meta_style())
            .color(k.c.text_weak)
            .hover_fill(k.c.hover)
            .py(3.0)
    };
    if let Some(url) = url {
        if !url.is_empty() {
            let url = url.clone();
            header = header.child(link("原文 ↗").key(format!("original-{id}")).on_press(
                move |s: &mut AppState| {
                    request_open_external(s, &url, "观点原文");
                },
            ));
        }
    } else {
        let target = id.clone();
        header = header.child(
            link("标为未读")
                .key(format!("unread-{target}"))
                .on_press(move |s: &mut AppState| mark_unread(s, &target)),
        );
    }
    let mut body = col()
        .w_full()
        .py(12.0)
        .px(14.0)
        .gap(4.0)
        .fill(if active {
            k.alpha(accent(&k), 0.048)
        } else {
            Color::TRANSPARENT
        })
        .border_sides(
            [0.0, 0.0, 0.0, 2.0],
            if active {
                accent(&k)
            } else {
                Color::TRANSPARENT
            },
        )
        .hover_fill(k.c.hover)
        .on_press(move |s: &mut AppState, tx: &mut Tx| open_article(s, &id, tx))
        .child(header)
        .child(
            text(title.clone())
                .font(heading_font(17.5))
                .color(k.c.text_strong)
                .wrap()
                .max_lines(2),
        );
    if !summary.is_empty() && title != summary {
        body = body.child(
            text(summary.clone())
                .font(body_style())
                .color(k.c.text_weak)
                .wrap()
                .max_lines(if s.page == Page::Done { 1 } else { 2 }),
        );
    }
    col()
        .w_full()
        .border_sides([1.0, 0.0, 0.0, 0.0], hairline(s, &k))
        .child(body)
}

fn viewport(name: &'static str) -> El {
    col()
        .key(name)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .on_mount(move |s: &mut AppState, tx| {
            if s.reading.origin == s.page && !s.open_id.is_empty() && s.open_id == s.selected_id {
                let prefix = if s.page == Page::Done {
                    "done"
                } else {
                    "opinion"
                };
                tx.scroll_center_unless_visible_in_instant(
                    name,
                    format!("{prefix}-{}", s.selected_id),
                );
            }
            tx.live_only();
        })
}

pub(super) fn done_view(s: &AppState, k: &Kit) -> El {
    let entries = articles(s);
    let header = heading(k, "已读文章", format!("{} 篇", entries.len()));
    let list = if entries.is_empty() {
        empty(k, "还没有已读文章")
    } else {
        article_list(s, entries)
    };
    col().w_full().grow(1.0).min_h(0.0).items_center().child(
        col()
            .w_full()
            .max_w(868.0)
            .grow(1.0)
            .min_h(0.0)
            .child(header)
            .child(viewport("done-scroll").px(24.0).child(list)),
    )
}

fn reset_selection(s: &mut AppState, tx: &mut Tx) {
    s.selected_id = article_ids(s).into_iter().next().unwrap_or_default();
    tx.scroll_to_instant("people-scroll", 0.0, 0.0);
}

fn topic_tabs(s: &AppState, k: &Kit) -> El {
    let mut tabs = row()
        .w_full()
        .h(37.0)
        .px(22.0)
        .gap(8.0)
        .items_center()
        .scroll_x()
        .border_sides([0.0, 0.0, 1.0, 0.0], hairline(s, k));
    let topics = std::iter::once(("", "全部话题")).chain(
        s.people
            .topics
            .iter()
            .map(|t| (t.key.as_str(), t.label.as_str())),
    );
    for (topic, label) in topics {
        let key = topic.to_owned();
        tabs = tabs.child(
            tab(k, label, None, topic == s.people_topic)
                .key(format!("people-topic-{topic}"))
                .on_press(move |s: &mut AppState, tx: &mut Tx| {
                    s.people_topic.clone_from(&key);
                    let active = &s.people_person;
                    if !key.is_empty()
                        && !active.is_empty()
                        && !s
                            .people
                            .person(active)
                            .is_some_and(|p| p.views.contains_key(&key))
                        && !s
                            .people
                            .items
                            .iter()
                            .any(|item| item.person == *active && item.topics.contains(&key))
                    {
                        s.people_person.clear();
                    }
                    reset_selection(s, tx);
                    tx.scroll_to_instant("authors-scroll", 0.0, 0.0);
                }),
        );
    }
    tabs
}

fn author_list(s: &AppState, k: &Kit) -> El {
    let mut counts = HashMap::<&str, usize>::new();
    for item in s.people.filtered_items(&s.people_topic, "") {
        *counts.entry(&item.person).or_default() += 1;
    }
    let mut list = col().w_full();
    let authors = std::iter::once(("", "全部作者", "", counts.values().sum())).chain(
        s.people.people.iter().filter_map(|person| {
            let n = counts.get(person.id.as_str()).copied().unwrap_or_default();
            (n > 0 || s.people_topic.is_empty() || person.views.contains_key(&s.people_topic))
                .then_some((
                    person.id.as_str(),
                    person.name.as_str(),
                    person.zh.as_str(),
                    n,
                ))
        }),
    );
    for (id, name, sub, n) in authors {
        let active = s.people_person == id;
        let ink = if active { accent(k) } else { k.c.text_strong };
        let key = id.to_owned();
        let mut person = col()
            .key(format!("author-{id}"))
            .w_full()
            .px(10.0)
            .py(11.0)
            .gap(3.0)
            .fill(if active {
                k.alpha(ink, 0.055)
            } else {
                Color::TRANSPARENT
            })
            .hover_fill(k.c.hover)
            .on_press(move |s: &mut AppState, tx: &mut Tx| {
                if s.people_person == key {
                    s.people_person.clear();
                } else {
                    s.people_person.clone_from(&key);
                }
                reset_selection(s, tx);
            })
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(6.0)
                    .child(
                        text(name.to_owned())
                            .font(TextStyle::new(14.0, 620.0).lh(19.0))
                            .color(ink)
                            .w(0.0)
                            .grow(1.0)
                            .truncate(),
                    )
                    .child(text(n.to_string()).font(meta_style()).color(k.c.text_muted)),
            );
        if !sub.is_empty() && sub != name {
            person = person.child(
                text(sub.to_owned())
                    .font(meta_style())
                    .color(k.c.text_weak)
                    .truncate(),
            );
        }
        list = list.child(person);
    }
    col()
        .key("authors-scroll")
        .w(192.0)
        .h_full()
        .pr(14.0)
        .border_sides([0.0, 1.0, 0.0, 0.0], hairline(s, k))
        .scroll(ScrollSpec::default())
        .child(list)
}

fn profile(s: &AppState, k: &Kit) -> El {
    let Some(person) = s.people.person(&s.people_person) else {
        return el().h(0.0);
    };
    let mut header = col().w_full().gap(6.0).pb(18.0).child(
        text(person.name.clone())
            .font(heading_font(21.0))
            .color(k.c.text_strong)
            .wrap(),
    );
    if !person.bio.is_empty() {
        header = header.child(
            text(person.bio.clone())
                .font(meta_style())
                .color(k.c.text_weak)
                .wrap(),
        );
    }
    let excerpt = person.views.get(&s.people_topic).unwrap_or(&person.summary);
    if !excerpt.is_empty() {
        header = header.child(
            text(excerpt.clone())
                .font(body_style())
                .color(k.c.text_base)
                .wrap(),
        );
    }
    header
}

pub(super) fn opinions_view(s: &AppState, k: &Kit) -> El {
    let mut page = col().w_full().grow(1.0).min_h(0.0);
    if s.people.people.is_empty() && s.people.items.is_empty() {
        return page.child(heading(k, "观点", String::new())).child(empty(
            k,
            if s.syncing {
                "正在同步观点…"
            } else {
                "暂无观点，联网同步后可查看"
            },
        ));
    }
    let entries = articles(s);
    let title = heading(k, "观点", format!("{} 条", entries.len()));
    let list = if entries.is_empty() {
        empty(k, "当前筛选下还没有观点")
    } else {
        article_list(s, entries)
    };
    let content = viewport("people-scroll").child(profile(s, k)).child(list);
    page = page.child(topic_tabs(s, k)).child(title);
    page.child(
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(22.0)
            .gap(20.0)
            .child(author_list(s, k))
            .child(col().w(0.0).grow(1.0).min_h(0.0).h_full().child(content)),
    )
}

pub(super) fn scene_done(s: &mut AppState) {
    load_iter2_library(s);
    s.page = Page::Done;
    for item in &s.items {
        s.read.insert(
            item.id.clone(),
            ReadRec {
                read: true,
                at: 0,
                how: "manual".into(),
                dirty: false,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn long_history_reveals_virtual_rows_and_marking_unread_stays_in_history() {
        let mut s = AppState::blank();
        s.demo = true;
        s.signed_in = true;
        s.page = Page::Done;
        for n in 0..1000 {
            let id = n.to_string();
            set_read_local(&mut s, &id, true, "manual");
            s.items.push(Item {
                id,
                title: format!("文章 {n}"),
                ..Item::default()
            });
        }
        s.selected_id = "998".into();
        let mut rt = Runtime::new(s, view, (980.0, 680.0), Env::new(false, 1.0));
        rt.frame(0.0);
        assert!(rt.find("done-0").is_some());
        assert!(rt.find("done-999").is_none());
        rt.update(|s, tx| assert!(dispatch(s, Command::Next, tx)));
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(0.0);
        assert!(rt.find("done-999").is_some());
        assert_eq!(rt.state.selected_id, "999");
        rt.click("unread-999");
        rt.frame(0.0);
        assert_eq!(rt.state.page, Page::Done);
        assert!(!rt.state.read["999"].read);
        assert_eq!(rt.state.selected_id, "998");
        rt.update(|s, tx| assert!(dispatch(s, Command::ToggleRead, tx)));
        assert_eq!(rt.state.selected_id, "997");
        assert!(!rt.state.read["998"].read);
    }

    #[test]
    fn opinions_linking_to_one_article_keep_distinct_navigation_keys() {
        let mut s = AppState::blank();
        scene_iter3_people(&mut s);
        let feed = s.items[0].id.clone();
        s.people.items[0].fid = feed.clone();
        s.people.items[1].fid = feed.clone();
        let ids = list_ids(&s);
        assert_eq!(ids[0], feed);
        assert_eq!(ids[1], s.people.items[1].id);
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());
    }

    #[test]
    fn opinion_filters_share_keyboard_and_reader_targets_at_minimum_width() {
        let mut s = AppState::blank();
        scene_iter3_people(&mut s);
        let feed = s.items[0].id.clone();
        let item = s
            .people
            .items
            .iter_mut()
            .find(|item| item.topics.contains(&"media".to_owned()))
            .unwrap();
        item.fid = feed.clone();
        let mut rt = Runtime::new(s, view, (980.0, 680.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.click("author-doug-shapiro");
        rt.frame(0.0);
        assert_eq!(article_ids(&rt.state).len(), 2);
        rt.click("people-topic-media");
        rt.frame(0.0);
        assert_eq!(rt.state.people_person, "doug-shapiro");
        assert_eq!(list_ids(&rt.state).as_slice(), std::slice::from_ref(&feed));
        assert_eq!(rt.state.selected_id, feed);
        assert!(rt.find(&format!("opinion-{feed}")).is_some());
        rt.click(&format!("original-{feed}"));
        rt.frame(0.0);
        assert!(rt.state.pending_external.is_some());
        assert_eq!(rt.state.page, Page::Opinions);
        rt.update(|s, tx| {
            dispatch(s, Command::Escape, tx);
            dispatch(s, Command::Open, tx);
        });
        assert_eq!(rt.state.open_id, feed);
        assert_eq!(rt.state.page, Page::Reader);
    }
}
