use super::*;
use crate::model::{apply_todo_op, TodoOp};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TodoFilter {
    All,
    Pending,
    Done,
    Removed,
}

impl TodoFilter {
    fn matches(self, item: &TodoItem) -> bool {
        match self {
            Self::All => !item.deleted,
            Self::Pending => !item.deleted && item.status != "done",
            Self::Done => !item.deleted && item.status == "done",
            Self::Removed => item.deleted,
        }
    }
}

/// True when the task was made from this article, under any of its ids.
pub(super) fn belongs_to(s: &AppState, todo: &TodoItem, id: &str) -> bool {
    todo.id == id || todo.feed_id == id || canonical(s, &todo.id) == id || canonical(s, &todo.feed_id) == id
}

/// The article a task opens. Imported tasks have their own IDs, so use the
/// linked article only for reading and the task ID for changes sent to
/// /api/todo.
fn article_of<'a>(s: &'a AppState, todo: &'a TodoItem, listed: &HashSet<&str>) -> &'a str {
    let linked = canonical(s, &todo.feed_id);
    if listed.contains(linked) {
        linked
    } else {
        canonical(s, &todo.id)
    }
}

// The second value identifies the row. It is the article id, except for a
// further task on the same article, which needs a row of its own to be
// selectable.
fn visible_todos(s: &AppState) -> impl Iterator<Item = (&TodoItem, String)> {
    let listed: HashSet<_> = s.items.iter().map(|it| it.id.as_str()).collect();
    let mut seen = HashSet::new();
    s.todos.iter().filter(|t| s.todo_filter.matches(t)).map(move |t| {
        let id = article_of(s, t, &listed);
        let row = if seen.insert(id) { id.to_owned() } else { format!("{ROW}{}", t.id) };
        (t, row)
    })
}

const ROW: &str = "task:";

/// The article behind a selected row.
pub(super) fn row_article(s: &AppState, row: &str) -> String {
    let todo = row.strip_prefix(ROW).and_then(|id| s.todos.iter().find(|t| t.id == id));
    let Some(todo) = todo else {
        return row.to_owned();
    };
    article_of(s, todo, &s.items.iter().map(|it| it.id.as_str()).collect()).to_owned()
}

pub(super) fn todo_ids(s: &AppState) -> Vec<String> {
    visible_todos(s).map(|(_, id)| id).collect()
}

pub(super) fn open_todo(s: &mut AppState, id: &str, tx: &mut Tx) {
    let Some((todo, _)) = visible_todos(s).find(|(_, target)| *target == id) else {
        return;
    };
    let url = todo.url.clone();
    s.selected_id = id.into();
    let article = row_article(s, id);
    if item_by_id(s, &article).is_some() {
        open_article(s, &article, tx);
    } else if let Some(link) = url::Url::parse(url.trim())
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
    {
        request_open_external(s, link.as_str(), "待办原文");
    } else {
        s.toast = "这条待办没有可打开的文章或链接".into();
        s.toast_until = now_ms() + 3000;
    }
}

fn save(s: &mut AppState, op: &TodoOp) -> Result<(), String> {
    if s.demo {
        let mut items = s.todos.iter().map(|t| (t.id.clone(), t.clone())).collect();
        if let Some(err) = apply_todo_op(&mut items, op, now_ms()) {
            return Err(err);
        }
        s.todos = items.into_values().collect();
        s.todos.sort_by(|a, b| {
            b.date
                .cmp(&a.date)
                .then(b.added_at.cmp(&a.added_at))
                .then(a.id.cmp(&b.id))
        });
    } else {
        let db = Db::open(&s.home).map_err(|e| e.to_string())?;
        db.enqueue_todo(op).map_err(|e| e.to_string())?;
        s.jobs.edited();
        s.todos = db.load_todos().map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn update_todo(s: &mut AppState, op: TodoOp) {
    let index = if s.page == Page::Todo {
        visible_todos(s).position(|(_, id)| id == s.selected_id)
    } else {
        None
    };
    if let Err(err) = save(s, &op) {
        s.toast = format!("待办保存失败：{err}");
        s.toast_until = now_ms() + 4000;
        return;
    }
    if let Some(index) = index {
        let ids = todo_ids(s);
        if !ids.contains(&s.selected_id) {
            s.selected_id = ids
                .get(index)
                .or_else(|| ids.last())
                .cloned()
                .unwrap_or_default();
        }
    }
}

pub(super) fn toggle_bookmark_id(s: &mut AppState, id: &str) {
    // Duplicate records can each carry a bookmark. Removing only one of them
    // would leave the article marked.
    let own: Vec<_> = s.todos.iter().filter(|t| belongs_to(s, t, id)).collect();
    let active: Vec<_> = own.iter().filter(|t| !t.deleted).map(|t| t.id.clone()).collect();
    if !active.is_empty() {
        for id in active {
            update_todo(s, TodoOp::Remove { id });
        }
        if s.page == Page::Feed && s.filter == Filter::Bookmarked {
            ensure_selection(s);
        }
        return;
    }
    let op = match own.first() {
        Some(t) => TodoOp::Restore { id: t.id.clone() },
        None => {
            let Some(item) = item_by_id(s, id) else {
                return;
            };
            TodoOp::Add {
                item: draft_from_item(item),
            }
        }
    };
    update_todo(s, op);
    if s.page == Page::Feed && s.filter == Filter::Bookmarked {
        ensure_selection(s);
    }
}

pub(super) fn toggle_bookmark(s: &mut AppState) {
    let id = action_id(s);
    toggle_bookmark_id(s, &id);
}

pub(super) fn todo_view(s: &AppState, k: &Kit) -> El {
    use TodoFilter::*;
    let filters = [
        (All, "全部"),
        (Pending, "待办"),
        (Done, "已完成"),
        (Removed, "已移除"),
    ];
    let labels = filters.map(|(filter, name)| {
        let count = s.todos.iter().filter(|t| filter.matches(t)).count();
        format!("{name} {count}")
    });
    let tabs = SegmentedControl::new(
        &labels,
        filters.iter().position(|(f, _)| *f == s.todo_filter),
    )
    .key("todo-filter")
    .width(Some(400.0))
    .on_pick(move |s: &mut AppState, i, tx| {
        s.todo_filter = filters[i].0;
        s.selected_id = todo_ids(s).into_iter().next().unwrap_or_default();
        tx.scroll_to_y("todo-scroll", 0.0);
    })
    .build(k);

    let mut list = col().w_full().max_w(720.0).pb(24.0);
    let mut rows = visible_todos(s).peekable();
    if rows.peek().is_none() {
        let message = match s.todo_filter {
            All => "还没有收藏。在文章里按 B，或点「加入书签」。",
            Pending => "没有待办事项。",
            Done => "还没有已完成的事项。",
            Removed => "没有已移除的事项。",
        };
        list = list.child(
            text(message)
                .pt(18.0)
                .font(body_style())
                .color(k.c.text_weak)
                .wrap(),
        );
    }
    for (todo, target) in rows {
        list = list.child(todo_row(s, k, todo, &target));
    }
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(20.0)
        .child(
            col().w_full().items_center().child(
                row()
                    .w_full()
                    .max_w(720.0)
                    .py(14.0)
                    .items_center()
                    .child(
                        text("待办工作台")
                            .font(TextStyle::new(20.0, 650.0).lh(28.0))
                            .color(k.c.text_strong)
                            .grow(1.0),
                    )
                    .child(tabs),
            ),
        )
        .child(
            col()
                .key("todo-scroll")
                .on_mount(|s: &mut AppState, tx| {
                    if s.reading.origin == Page::Todo && !s.selected_id.is_empty() {
                        tx.scroll_center_unless_visible_in_instant(
                            "todo-scroll",
                            format!("todo-{}", s.selected_id),
                        );
                    }
                    tx.live_only();
                })
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(col().w_full().items_center().child(list)),
        )
}

fn todo_row(s: &AppState, k: &Kit, todo: &TodoItem, target: &str) -> El {
    let selected = s.selected_id == target;
    let done = todo.status == "done";
    let open_id = target.to_owned();
    let status = if done { "已完成" } else { "待办" };
    let detail = [todo.category.as_str(), todo.date.as_str()]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let mut body = col()
        .grow(1.0)
        .gap(5.0)
        .on_press(move |s: &mut AppState, tx: &mut Tx| open_todo(s, &open_id, tx))
        .child(
            text(todo.title.clone())
                .font(title_style())
                .color(if done { k.c.text_weak } else { k.c.text_strong })
                .wrap(),
        );
    if !todo.note.is_empty() {
        body = body.child(
            text(todo.note.clone())
                .font(body_style())
                .color(k.c.text_weak)
                .wrap()
                .max_lines(2),
        );
    }
    body = body.child(
        row()
            .gap(10.0)
            .items_center()
            .child(text(status).font(meta_style()).color(if done {
                k.c.success.fg
            } else {
                k.c.text_accent
            }))
            .child(text(detail).font(meta_style()).color(k.c.text_muted)),
    );

    let mut card = row()
        .key(format!("todo-{target}"))
        .w_full()
        .gap(12.0)
        .items_center()
        .py(16.0)
        .px(10.0)
        .fill(if selected {
            k.alpha(k.c.text_accent, 0.06)
        } else {
            Color::TRANSPARENT
        })
        .border_sides([1.0, 0.0, 0.0, 0.0], hairline(s, k))
        .child(body);
    if !todo.deleted {
        let id = todo.id.clone();
        card = card.child(
            Button::new(if done { "设为待办" } else { "标为完成" })
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut AppState| {
                    update_todo(
                        s,
                        TodoOp::Status {
                            id: id.clone(),
                            status: if done { "todo" } else { "done" }.into(),
                        },
                    )
                })
                .build(k),
        );
    }
    let id = todo.id.clone();
    let deleted = todo.deleted;
    card.child(
        Button::new(if deleted { "恢复" } else { "移除" })
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(move |s: &mut AppState| {
                let id = id.clone();
                update_todo(
                    s,
                    if deleted {
                        TodoOp::Restore { id }
                    } else {
                        TodoOp::Remove { id }
                    },
                );
            })
            .build(k),
    )
}

pub(super) fn scene(s: &mut AppState) {
    scene_feed(s);
    s.todos.clear();
    let ids: Vec<_> = s.items.iter().take(4).map(|item| item.id.clone()).collect();
    for id in &ids {
        toggle_bookmark_id(s, id);
    }
    if let [_, done, _, removed] = ids.as_slice() {
        update_todo(
            s,
            TodoOp::Status {
                id: done.clone(),
                status: "done".into(),
            },
        );
        update_todo(
            s,
            TodoOp::Remove {
                id: removed.clone(),
            },
        );
    }
    s.page = Page::Todo;
    s.selected_id = todo_ids(s).into_iter().next().unwrap_or_default();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{parse_todo_list, parse_todo_op};

    fn sample() -> AppState {
        let mut s = AppState::blank();
        scene_feed(&mut s);
        s.page = Page::Todo;
        s.todos = parse_todo_list(
            r#"[
            {"id":"task_1","feedId":"ab32ee925d","title":"棋","note":"带笔记"},
            {"id":"task_2","feedId":"gone","title":"旧链接","url":"https://example.test/old"},
            {"id":"task_3","title":"无效链接","url":"javascript:alert(1)","status":"done"}
        ]"#,
        )
        .unwrap();
        s
    }

    #[test]
    fn filters_follow_status_and_removal() {
        let mut s = sample();
        s.todo_filter = TodoFilter::Pending;
        let id = "task_1".to_string();
        assert_eq!(todo_ids(&s), ["ab32ee925d", "task_2"]);
        s.selected_id = "ab32ee925d".into();
        update_todo(
            &mut s,
            TodoOp::Status {
                id: id.clone(),
                status: "done".into(),
            },
        );
        assert_eq!(todo_ids(&s), ["task_2"]);
        assert_eq!(s.selected_id, "task_2");
        s.todo_filter = TodoFilter::Done;
        assert_eq!(todo_ids(&s), ["ab32ee925d", "task_3"]);
        toggle_bookmark_id(&mut s, "ab32ee925d");
        assert_eq!(todo_ids(&s), ["task_3"]);
        s.todo_filter = TodoFilter::Removed;
        assert_eq!(todo_ids(&s), ["ab32ee925d"]);
        toggle_bookmark_id(&mut s, "ab32ee925d");
        assert!(todo_ids(&s).is_empty());
        assert_eq!(s.todos[0].status, "done");
        assert_eq!(s.todos[0].note, "带笔记");
        update_todo(
            &mut s,
            TodoOp::Status {
                id,
                status: "todo".into(),
            },
        );
        s.todo_filter = TodoFilter::Pending;
        assert_eq!(todo_ids(&s), ["ab32ee925d", "task_2"]);
    }

    #[test]
    fn external_tasks_use_confirmation_and_skip_invalid_urls() {
        let mut s = sample();
        let mut tx = Tx::default();
        open_todo(&mut s, "task_2", &mut tx);
        assert_eq!(s.page, Page::Todo);
        assert_eq!(
            s.pending_external.take().unwrap().0,
            "https://example.test/old"
        );
        open_todo(&mut s, "task_3", &mut tx);
        assert!(s.pending_external.is_none());
        assert_eq!(s.page, Page::Todo);
        assert!(!s.toast.is_empty());
        open_todo(&mut s, "ab32ee925d", &mut tx);
        assert_eq!(s.page, Page::Reader);
        assert_eq!(s.open_id, "ab32ee925d");
    }

    #[test]
    fn queued_edits_use_task_ids_and_survive_stale_sync() {
        let mut s = sample();
        s.home = std::env::temp_dir().join(format!("df-todo-{}-{}", std::process::id(), now_ms()));
        s.demo = false;
        let db = Db::open(&s.home).unwrap();
        let original = s.todos.clone();
        db.replace_todos(&original).unwrap();
        let status = TodoOp::Status {
            id: "task_1".into(),
            status: "done".into(),
        };
        update_todo(&mut s, status.clone());
        let first = db.outbox().unwrap()[0].seq;
        toggle_bookmark_id(&mut s, "ab32ee925d");
        db.ack(&[first]).unwrap();
        db.replace_todos(&original).unwrap();
        assert!(
            db.load_todos()
                .unwrap()
                .iter()
                .find(|t| t.id == "task_1")
                .unwrap()
                .deleted
        );
        toggle_bookmark_id(&mut s, "ab32ee925d");
        let ops: Vec<_> = db
            .outbox()
            .unwrap()
            .iter()
            .map(|r| parse_todo_op(&serde_json::from_str(&r.payload).unwrap()).unwrap())
            .collect();
        assert_eq!(
            ops,
            [
                TodoOp::Remove {
                    id: "task_1".into()
                },
                TodoOp::Restore {
                    id: "task_1".into()
                }
            ]
        );
        let t = s.todos.iter().find(|t| t.id == "task_1").unwrap();
        assert_eq!(t.feed_id, "ab32ee925d");
        assert!(t.dirty && !t.deleted);
        assert_eq!(t.status, "done");
        assert_eq!(t.note, "带笔记");
        drop(db);
        let _ = std::fs::remove_dir_all(s.home);
    }

    #[test]
    fn duplicate_bookmarks_have_their_own_rows_and_are_removed_together() {
        let mut s = sample();
        let main = "ab32ee925d";
        s.aliases.insert("old_copy".into(), main.into());
        s.todos = parse_todo_list(
            r#"[
            {"id":"task_1","feedId":"ab32ee925d","title":"棋","note":"带笔记"},
            {"id":"old_copy","title":"同一篇","note":"另一条笔记"},
            {"id":"task_2","title":"旧链接","url":"https://example.test/old"}
        ]"#,
        )
        .unwrap();
        // Both notes stay visible, and the keyboard can pass the second row.
        let rows = todo_ids(&s);
        assert_eq!(rows, [main, "task:old_copy", "task_2"]);
        s.selected_id = main.into();
        for row in &rows[1..] {
            assert!(apply_command(&mut s, Command::Next));
            assert_eq!(&s.selected_id, row);
        }
        s.selected_id = rows[1].clone();
        assert_eq!(action_id(&s), main);
        open_todo(&mut s, &rows[1], &mut Tx::default());
        assert_eq!(s.open_id, main);
        assert_eq!(s.reading.order.iter().filter(|id| *id == main).count(), 1);

        s.page = Page::Feed;
        s.filter = Filter::Bookmarked;
        assert_eq!(visible_ids(&s), [main]);
        assert!(is_bookmarked(&s, main));
        toggle_bookmark_id(&mut s, main);
        assert!(!is_bookmarked(&s, main));
        assert!(visible_ids(&s).is_empty());
        assert_eq!(s.todos.iter().filter(|t| t.deleted).count(), 2);
        assert!(s.todos.iter().any(|t| t.id == "old_copy" && t.note == "另一条笔记"), "notes are kept");
        toggle_bookmark_id(&mut s, main);
        assert!(is_bookmarked(&s, main));
    }
}
