//! Keyboard shortcut mapping. Single-key commands stay inert while a text field has focus.

use rune::{Key, Mods};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Next,
    Prev,
    ColumnLeft,
    ColumnRight,
    /// Scroll the open article by a few lines, down for positive.
    LineScroll(i32),
    PageScroll(i32),
    ArticleStart,
    ArticleEnd,
    Open,
    OpenOriginal,
    Back,
    ToggleRead,
    ToggleBookmark,
    TabSummary,
    TabOriginal,
    TabToggle,
    TabPrev,
    TabNext,
    View(u8),
    FocusSearch,
    Sync,
    ToggleTheme,
    ToggleShortcuts,
    CopyLink,
    /// Switch between the translation and the original inside one version.
    Language,
    /// Open the composer for the article being read.
    Compose,
    /// Show or hide the headings of the open article.
    ToggleToc,
    /// Return to the parked article.
    Resume,
    Escape,
}

/// Map a key event to a command.
///
/// `text_focused` gates every single-key shortcut. Escape is reported separately so the
/// caller can blur the field. Command-modified shortcuts such as ⌘K and ⌘R still fire.
pub fn command_for(key: &Key, mods: Mods, text_focused: bool, in_reader: bool) -> Option<Command> {
    if matches!(key, Key::Escape) {
        return Some(Command::Escape);
    }
    if (mods.cmd || mods.ctrl) && !mods.alt {
        let chord = match key {
            Key::Command(c) => Some(c.to_ascii_lowercase()),
            Key::Text(text) if text.len() == 1 => text.chars().next().map(|c| c.to_ascii_lowercase()),
            _ => None,
        };
        if let Some(c) = chord {
            return match c {
                'k' => Some(Command::FocusSearch),
                'r' => Some(Command::Sync),
                _ => None,
            };
        }
    }
    if text_focused {
        return None;
    }
    if mods.cmd || mods.alt || mods.ctrl {
        return None;
    }
    match key {
        Key::PageDown if in_reader => Some(Command::PageScroll(1)),
        Key::PageUp if in_reader => Some(Command::PageScroll(-1)),
        Key::Home if in_reader => Some(Command::ArticleStart),
        Key::End if in_reader => Some(Command::ArticleEnd),
        Key::Down => Some(Command::Next),
        Key::Up => Some(Command::Prev),
        Key::Right => Some(if in_reader { Command::TabNext } else { Command::Open }),
        Key::Left => Some(Command::Back),
        Key::Enter => Some(Command::Open),
        Key::Backspace => Some(Command::Back),
        Key::Tab if in_reader && !mods.shift => Some(Command::TabToggle),
        Key::Text(text) => text_command(text, mods.shift, in_reader),
        _ => None,
    }
}

fn text_command(text: &str, shift: bool, in_reader: bool) -> Option<Command> {
    if in_reader {
        match text {
            " " => return Some(Command::PageScroll(if shift { -1 } else { 1 })),
            "G" => return Some(Command::ArticleEnd),
            "g" => return Some(if shift { Command::ArticleEnd } else { Command::ArticleStart }),
            "h" | "H" if !shift => return Some(Command::Prev),
            "l" | "L" if !shift => return Some(Command::Next),
            "j" | "J" if !shift => return Some(Command::LineScroll(1)),
            "k" | "K" if !shift => return Some(Command::LineScroll(-1)),
            _ => {}
        }
    }
    if text == "?" || (shift && text == "/") {
        return Some(Command::ToggleShortcuts);
    }
    if shift {
        return match text {
            "O" | "o" => Some(Command::OpenOriginal),
            _ => None,
        };
    }
    match text {
        "j" | "J" => Some(Command::Next),
        "k" | "K" => Some(Command::Prev),
        "l" | "L" => Some(Command::Open),
        "h" | "H" => Some(Command::Back),
        "o" => Some(Command::Open),
        "v" | "V" => Some(Command::OpenOriginal),
        "m" | "M" => Some(Command::ToggleRead),
        "b" | "B" | "s" | "S" => Some(Command::ToggleBookmark),
        "[" => Some(Command::Prev),
        "]" => Some(Command::Next),
        "/" => Some(Command::FocusSearch),
        "r" | "R" => Some(Command::Sync),
        "d" | "D" => Some(Command::ToggleTheme),
        "c" | "C" => Some(Command::CopyLink),
        "t" | "T" if in_reader => Some(Command::Language),
        "e" | "E" if in_reader => Some(Command::Compose),
        "i" | "I" if in_reader => Some(Command::ToggleToc),
        "u" | "U" if !in_reader => Some(Command::Resume),
        "1" => Some(Command::View(1)),
        "2" => Some(Command::View(2)),
        "3" => Some(Command::View(3)),
        "4" => Some(Command::View(4)),
        _ if in_reader => None,
        _ => None,
    }
}

pub const SHORTCUT_GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "推荐与列表",
        &[
            ("J / ↓", "同栏向下，专题内逐篇移动"),
            ("K / ↑", "同栏向上，专题内逐篇移动"),
            ("← / →", "推荐页切换到同行的左栏或右栏"),
            ("Enter / O / L", "打开选中项"),
            ("U", "回到刚才读到的位置"),
        ],
    ),
    (
        "阅读页",
        &[
            ("H / ↑ / [", "上一篇"),
            ("L / ↓ / ]", "下一篇"),
            ("J / K", "在本篇内向下或向上滚动"),
            ("Tab / →", "切换到下一个阅读版本"),
            ("← / Backspace", "上一个版本，在首个版本时返回"),
            ("T", "在中文译文与原文的对应位置之间切换"),
            ("E", "记下这篇的创作角度；已选中的文字会一并带入"),
            ("空格 / Shift+空格", "向下或向上翻一页"),
            ("g / G", "跳到文章开头或结尾"),
            ("I", "打开或收起本篇目录"),
            ("Esc", "先收起目录，再返回原列表；U 可回到刚才的位置"),
        ],
    ),
    (
        "常用操作",
        &[
            ("Shift+O / V", "在浏览器打开原文"),
            ("M", "标为已读或未读"),
            ("B / S", "收藏或取消收藏"),
            ("C", "复制链接"),
            ("Esc", "关闭浮层或清空搜索"),
        ],
    ),
    (
        "视图",
        &[
            ("1", "推荐"),
            ("2", "专题"),
            ("3", "待办"),
            ("4", "设置"),
            ("/ 或 Ctrl/⌘ + K", "聚焦搜索"),
            ("R 或 Ctrl/⌘ + R", "立即同步"),
            ("D", "切换浅色与深色"),
            ("?", "打开或关闭快捷键一览"),
        ],
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn text(ch: &str) -> Key {
        Key::Text(ch.into())
    }

    #[test]
    fn single_keys_map_when_no_field_is_focused() {
        let none = Mods::NONE;
        assert_eq!(command_for(&text("j"), none, false, false), Some(Command::Next));
        assert_eq!(command_for(&text("l"), none, false, false), Some(Command::Open));
        assert_eq!(command_for(&text("h"), none, false, false), Some(Command::Back));
        assert_eq!(command_for(&Key::Right, none, false, false), Some(Command::Open));
        assert_eq!(command_for(&Key::Right, none, false, true), Some(Command::TabNext));
        assert_eq!(command_for(&Key::Left, none, false, true), Some(Command::Back));
        assert_eq!(command_for(&Key::Down, none, false, false), Some(Command::Next));
        assert_eq!(command_for(&text("k"), none, false, false), Some(Command::Prev));
        assert_eq!(command_for(&Key::Enter, none, false, false), Some(Command::Open));
        assert_eq!(command_for(&text("o"), none, false, false), Some(Command::Open));
        assert_eq!(
            command_for(&text("O"), Mods { shift: true, ..Mods::NONE }, false, false),
            Some(Command::OpenOriginal)
        );
        assert_eq!(command_for(&text("v"), none, false, false), Some(Command::OpenOriginal));
        assert_eq!(command_for(&text("m"), none, false, false), Some(Command::ToggleRead));
        assert_eq!(command_for(&text("b"), none, false, false), Some(Command::ToggleBookmark));
        assert_eq!(command_for(&text("s"), none, false, false), Some(Command::ToggleBookmark));
        assert_eq!(command_for(&text("["), none, false, true), Some(Command::Prev));
        assert_eq!(command_for(&text("]"), none, false, true), Some(Command::Next));
        assert_eq!(command_for(&Key::Tab, none, false, true), Some(Command::TabToggle));
        assert_eq!(command_for(&text("1"), none, false, false), Some(Command::View(1)));
        assert_eq!(command_for(&text("/"), none, false, false), Some(Command::FocusSearch));
        assert_eq!(command_for(&text("r"), none, false, false), Some(Command::Sync));
        assert_eq!(command_for(&text("d"), none, false, false), Some(Command::ToggleTheme));
        assert_eq!(command_for(&text("c"), none, false, true), Some(Command::CopyLink));
        assert_eq!(command_for(&text("t"), none, false, true), Some(Command::Language));
        assert_eq!(command_for(&text("e"), none, false, true), Some(Command::Compose));
        assert_eq!(command_for(&text("i"), none, false, true), Some(Command::ToggleToc));
        assert_eq!(command_for(&text("i"), none, false, false), None);
        assert_eq!(command_for(&text("u"), none, false, false), Some(Command::Resume));
        assert_eq!(command_for(&text("t"), none, true, true), None);
        assert_eq!(command_for(&text("e"), none, true, true), None);
        assert_eq!(command_for(&text("u"), none, true, false), None);
        assert_eq!(command_for(&text("?"), none, false, false), Some(Command::ToggleShortcuts));
    }

    #[test]
    fn reader_letters_move_between_articles_and_scroll_within_one() {
        let shift = Mods { shift: true, ..Mods::NONE };
        for (key, command) in [
            ("h", Command::Prev),
            ("l", Command::Next),
            ("j", Command::LineScroll(1)),
            ("k", Command::LineScroll(-1)),
        ] {
            // Caps Lock sends the capital letter without Shift.
            for key in [key.to_owned(), key.to_uppercase()] {
                assert_eq!(command_for(&text(&key), Mods::NONE, false, true), Some(command));
                assert_eq!(command_for(&text(&key), Mods::NONE, true, true), None);
                assert_eq!(command_for(&text(&key), shift, false, true), None);
            }
        }
    }

    #[test]
    fn text_focus_blocks_single_keys_but_not_escape_or_command_chords() {
        let none = Mods::NONE;
        assert_eq!(command_for(&text("j"), none, true, false), None);
        assert_eq!(command_for(&text("h"), none, true, true), None);
        assert_eq!(command_for(&text("l"), none, true, false), None);
        assert_eq!(command_for(&text("k"), none, true, true), None);
        assert_eq!(command_for(&text("m"), none, true, true), None);
        assert_eq!(command_for(&text("/"), none, true, false), None);
        assert_eq!(command_for(&text("?"), none, true, false), None);
        assert_eq!(command_for(&Key::Enter, none, true, false), None);
        assert_eq!(command_for(&Key::Backspace, none, true, false), None);
        assert_eq!(command_for(&Key::Escape, none, true, false), Some(Command::Escape));
        assert_eq!(
            command_for(&Key::Command('k'), Mods { cmd: true, ..Mods::NONE }, true, false),
            Some(Command::FocusSearch)
        );
        assert_eq!(
            command_for(&Key::Command('r'), Mods { cmd: true, ..Mods::NONE }, true, false),
            Some(Command::Sync)
        );
        assert_eq!(
            command_for(&Key::Command('k'), Mods { ctrl: true, ..Mods::NONE }, false, false),
            Some(Command::FocusSearch)
        );
    }

    #[test]
    fn tab_switches_reader_tabs_only_inside_the_reader() {
        assert_eq!(command_for(&Key::Tab, Mods::NONE, false, false), None);
        assert_eq!(command_for(&Key::Tab, Mods::NONE, false, true), Some(Command::TabToggle));
    }
}
