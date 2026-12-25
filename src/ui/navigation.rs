//! Map keyboard movement to the same cards and virtual rows as feed_view.
use super::*;

pub(super) fn overlay_open(s: &AppState) -> bool {
    s.composer_open
        || !s.approve_task.is_empty()
        || s.lightbox.is_some()
        || s.shortcuts_open
        || s.pending_external.is_some()
}

pub(super) fn command(s: &AppState, ev: &KeyEvent, text_focused: bool) -> Option<Command> {
    // Only the feed grid gives the arrow keys a column meaning.
    let command = keys::command_for(&ev.key, ev.mods, text_focused, s.page == Page::Reader)?;
    if s.page == Page::Feed && s.pending_external.is_none() && !overlay_open(s) {
        match ev.key {
            Key::Left => return Some(Command::ColumnLeft),
            Key::Right => return Some(Command::ColumnRight),
            _ => {}
        }
    }
    Some(command)
}

impl FeedEntry {
    fn articles(&self) -> &[String] {
        match self {
            Self::Item(id) => std::slice::from_ref(id),
            Self::Topic { items, .. } => items,
        }
    }
}

fn move_in_feed(s: &mut AppState, command: Command, tx: &mut Tx) -> bool {
    let entries = feed_entries(s, &visible_ids(s));
    if entries.is_empty() {
        s.selected_id.clear();
        return false;
    }
    let (card, article) = entries
        .iter()
        .enumerate()
        .find_map(|(card, entry)| {
            let article = entry
                .articles()
                .iter()
                .position(|id| id == &s.selected_id)?;
            Some((card, article))
        })
        .unwrap_or((0, 0));

    // A topic occupies one cell. Its preview follows the highlighted article,
    // including members beyond the first three. Never wrap to the other column.
    let (card, article) = match command {
        Command::Next if article + 1 < entries[card].articles().len() => (card, article + 1),
        Command::Next if card + 2 < entries.len() => (card + 2, 0),
        Command::Prev if article > 0 => (card, article - 1),
        Command::Prev if card >= 2 => (card - 2, entries[card - 2].articles().len() - 1),
        Command::ColumnLeft if card % 2 == 1 => (card - 1, 0),
        Command::ColumnRight if card % 2 == 0 && card + 1 < entries.len() => (card + 1, 0),
        _ => (card, article),
    };
    let id = &entries[card].articles()[article];
    s.selected_id.clone_from(id);
    caching::hint(s, id, true, tx);
    // A card's element key is unavailable until its virtual row is mounted.
    tx.scroll_into_view_in("feed-scroll", posters::row_key(&entries, card / 2));
    true
}

pub(super) fn move_selection(s: &mut AppState, command: Command, tx: &mut Tx) -> bool {
    if s.page == Page::Feed {
        return move_in_feed(s, command, tx);
    }
    let delta = match command {
        Command::Next => 1,
        Command::Prev => -1,
        _ => return false,
    };
    if s.page == Page::Reader {
        return reader_step(s, delta, tx);
    }
    let prefix = match s.page {
        Page::Todo => "todo",
        Page::Topic => "tl",
        Page::Done => "done",
        Page::Opinions => "opinion",
        _ => return false,
    };
    let ids = list_ids(s);
    if ids.is_empty() {
        return false;
    }
    let index = ids.iter().position(|id| id == &s.selected_id).unwrap_or(0);
    let next = index
        .saturating_add_signed(delta as isize)
        .min(ids.len() - 1);
    s.selected_id.clone_from(&ids[next]);
    tx.scroll_into_view(format!("{prefix}-{}", s.selected_id));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Mods, Runtime};

    fn grid(count: usize) -> AppState {
        let mut s = AppState::blank();
        s.page = Page::Feed;
        s.signed_in = true;
        s.demo = true;
        s.items = (0..count)
            .map(|i| Item {
                id: i.to_string(),
                title: format!("文章 {i}"),
                kind: "article".into(),
                ..Item::default()
            })
            .collect();
        ensure_selection(&mut s);
        s
    }

    fn key(key: Key) -> KeyEvent {
        KeyEvent {
            key,
            mods: Mods::NONE,
        }
    }

    fn press(s: &mut AppState, k: Key) {
        assert!(on_key(s, &key(k), &mut Tx::default()));
    }

    #[test]
    fn feed_arrows_stay_in_row_or_column_and_enter_opens_the_selection() {
        let mut s = grid(5);
        for (k, id) in [
            (Key::Up, "0"),
            (Key::Right, "1"),
            (Key::Right, "1"),
            (Key::Text("j".into()), "3"),
            (Key::Down, "3"),
            (Key::Left, "2"),
            (Key::Down, "4"),
            (Key::Right, "4"),
            (Key::Text("k".into()), "2"),
        ] {
            press(&mut s, k);
            assert_eq!(s.selected_id, id);
            assert_eq!(s.page, Page::Feed);
        }
        press(&mut s, Key::Enter);
        assert_eq!(s.page, Page::Reader);
        assert_eq!(s.open_id, "2");
    }

    #[test]
    fn topic_members_follow_their_card_even_when_filtered_and_grouped() {
        let mut s = grid(9);
        for index in [0, 3, 5, 7] {
            s.items[index].topic_ids.push("group".into());
        }
        // Visible rows: [0, 3, 5, 7] | 1,   4 | 6,   8 | empty.
        set_read_local(&mut s, "2", true, "manual");
        for id in ["3", "5", "7", "4"] {
            press(&mut s, Key::Down);
            assert_eq!(s.selected_id, id);
        }
        press(&mut s, Key::Up);
        assert_eq!(s.selected_id, "7");
        press(&mut s, Key::Right);
        assert_eq!(s.selected_id, "1");
        press(&mut s, Key::Down);
        assert_eq!(s.selected_id, "6");
        press(&mut s, Key::Left);
        assert_eq!(s.selected_id, "4");
    }

    #[test]
    fn feed_arrows_do_not_steal_text_dialog_or_reader_keys() {
        let mut s = grid(4);
        assert_eq!(command(&s, &key(Key::Right), true), None);
        s.shortcuts_open = true;
        press(&mut s, Key::Left);
        assert!(!s.shortcuts_open);
        s.pending_external = Some(("https://example.test".into(), "原文".into()));
        press(&mut s, Key::Left);
        assert!(s.pending_external.is_none());
        assert_eq!(s.selected_id, "0");
        s.items[0].read_tabs = vec!["sum".into(), "full".into()];
        press(&mut s, Key::Text("l".into()));
        assert_eq!(s.page, Page::Reader);
        press(&mut s, Key::Right);
        assert_eq!(s.reader_tab, 1);
        press(&mut s, Key::Text("l".into()));
        assert_eq!((s.open_id.as_str(), s.reader_tab), ("1", 0));
        press(&mut s, Key::Text("h".into()));
        assert_eq!((s.open_id.as_str(), s.page == Page::Reader), ("0", true));
        press(&mut s, Key::Right);
        assert_eq!(s.reader_tab, 1);
        press(&mut s, Key::Left);
        assert_eq!(s.reader_tab, 0);
        press(&mut s, Key::Text("]".into()));
        assert_eq!(s.open_id, "1");
        press(&mut s, Key::Left);
        assert_eq!(s.page, Page::Feed);
    }

    fn letter(rt: &mut Runtime<AppState>, text: &str) {
        rt.key(key(Key::Text(text.into())));
        for _ in 0..4 {
            rt.frame(0.016);
        }
    }

    #[test]
    fn reader_letters_scroll_inside_an_article_and_step_between_articles() {
        let mut s = grid(3);
        let body = "<p>这是用来验证滚动的测试段落。</p>".repeat(120);
        for item in &mut s.items {
            item.read_tabs = vec!["sum".into(), "full".into()];
            for tab in ["sum", "full"] {
                s.docs.insert((item.id.clone(), tab.into()), body.clone());
            }
        }
        open_article(&mut s, "1", &mut Tx::default());
        let mut rt = Runtime::new(s, view, (980.0, 680.0), Env::new(false, 1.0));
        rt.on_key = Some(on_key);
        for _ in 0..4 {
            rt.frame(0.016);
        }
        letter(&mut rt, "k");
        assert_eq!(rt.state.scroll_y, 0.0);
        letter(&mut rt, "j");
        let line = rt.state.scroll_y;
        assert!(line > 0.0 && line < 300.0, "{line}");
        // A held key may repeat before the next frame.
        rt.key(key(Key::Text("j".into())));
        letter(&mut rt, "j");
        assert!((rt.state.scroll_y - 3.0 * line).abs() < 1.0);
        letter(&mut rt, "k");
        assert!((rt.state.scroll_y - 2.0 * line).abs() < 1.0);
        assert_eq!((rt.state.open_id.as_str(), rt.state.reader_tab), ("1", 0));

        rt.update(|s, tx| assert!(switch_reader_tab(s, 1, tx)));
        letter(&mut rt, "l");
        assert_eq!(rt.state.open_id, "2");
        letter(&mut rt, "l");
        assert_eq!(rt.state.open_id, "2", "the last article has no next one");
        letter(&mut rt, "h");
        letter(&mut rt, "h");
        assert_eq!(rt.state.open_id, "0");
        letter(&mut rt, "h");
        assert_eq!(rt.state.open_id, "0");
        assert!(rt.state.page == Page::Reader, "H never leaves the article");
    }

    #[test]
    fn letters_typed_into_any_field_do_not_move_or_scroll() {
        // The composer opens over the reader. Its note, title and label fields
        // and the feed search must all receive the letters as text.
        let mut s = grid(3);
        s.role = "admin".into();
        for item in &mut s.items {
            item.title.push_str(" hjkl");
        }
        s.docs.insert(("1".into(), "sum".into()), "<p>正文</p>".repeat(200));
        open_article(&mut s, "1", &mut Tx::default());
        open_composer_for(&mut s, "1");
        let mut rt = Runtime::new(s, view, (980.0, 680.0), Env::new(false, 1.0));
        rt.on_key = Some(on_key);
        for _ in 0..4 {
            rt.frame(0.016);
        }
        for label in ["角度简称", "创作角度 / 想法", "任务标题"] {
            rt.click_by_role("textbox", label);
            for text in ["h", "j", "k", "l"] {
                letter(&mut rt, text);
            }
        }
        assert!(rt.state.composer_open);
        assert_eq!(rt.state.composer_label.text, "hjkl");
        assert_eq!(rt.state.composer_angle.text, "hjkl");
        assert_eq!(rt.state.composer_title.text.matches("hjkl").count(), 2);
        assert_eq!((rt.state.open_id.as_str(), rt.state.scroll_y), ("1", 0.0));

        rt.update(|s, _| s.composer_open = false);
        rt.update(|s, tx| assert!(dispatch(s, Command::FocusSearch, tx)));
        for _ in 0..4 {
            rt.frame(0.016);
        }
        let selected = rt.state.selected_id.clone();
        for text in ["h", "j", "k", "l"] {
            letter(&mut rt, text);
        }
        assert_eq!(rt.state.search.text, "hjkl");
        assert!(rt.state.page == Page::Feed);
        assert_eq!(rt.state.selected_id, selected);
    }

    #[test]
    fn opening_an_article_from_search_lets_reader_keys_scroll_at_once() {
        let mut s = grid(3);
        s.docs.insert(("1".into(), "sum".into()), "<p>这是用来验证滚动的测试段落。</p>".repeat(80));
        let mut rt = Runtime::new(s, view, (980.0, 680.0), Env::new(false, 1.0));
        rt.on_key = Some(on_key);
        for _ in 0..4 {
            rt.frame(0.016);
        }
        rt.update(|s, tx| assert!(dispatch(s, Command::FocusSearch, tx)));
        for _ in 0..4 {
            rt.frame(0.016);
        }
        letter(&mut rt, "a");
        assert_eq!(rt.state.search.text, "a");
        rt.update(|s, tx| open_article(s, "1", tx));
        for _ in 0..8 {
            rt.frame(0.016);
        }
        assert_eq!(rt.state.page, Page::Reader);
        letter(&mut rt, "j");
        assert!(rt.state.scroll_y > 0.0, "j scrolls the article instead of typing into search");
        assert_eq!(rt.state.search.text, "a");
    }

    #[test]
    fn composer_opens_ready_to_type_and_reader_keys_stay_behind_it() {
        let mut s = grid(3);
        s.role = "admin".into();
        s.docs.insert(("1".into(), "sum".into()), "<p>正文</p>".repeat(200));
        open_article(&mut s, "1", &mut Tx::default());
        let mut rt = Runtime::new(s, view, (980.0, 680.0), Env::new(false, 1.0));
        rt.on_key = Some(on_key);
        for _ in 0..6 {
            rt.frame(0.016);
        }
        rt.update(|s, tx| open_item_composer(s, tx));
        for _ in 0..6 {
            rt.frame(0.016);
        }
        for text in ["d", "r", "a", "f", "t"] {
            letter(&mut rt, text);
        }
        letter(&mut rt, "j");
        letter(&mut rt, "l");
        letter(&mut rt, "t");
        assert!(rt.state.composer_open);
        assert_eq!(rt.state.composer_angle.text, "draftjlt");
        assert_eq!((rt.state.open_id.as_str(), rt.state.reader_tab, rt.state.scroll_y), ("1", 0, 0.0));
    }

    #[test]
    fn moving_to_an_unmounted_right_card_reveals_its_virtual_row() {
        let mut s = grid(100);
        s.selected_id = "98".into();
        let mut rt = Runtime::new(s, view, (980.0, 680.0), Env::new(false, 1.0));
        rt.on_key = Some(on_key);
        rt.frame(0.0);
        assert!(rt.find("feed-99").is_none());
        rt.key(key(Key::Right));
        rt.frame(0.0);
        rt.settle_all();
        rt.frame(0.0);
        assert_eq!(rt.state.selected_id, "99");
        assert!(rt.find("feed-99").is_some());
    }
}
