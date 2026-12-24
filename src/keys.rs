//! Keyboard shortcut mapping. Single-key commands stay inert while a text field has focus.

use rune::{Key, Mods};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Next,
    Prev,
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
        "l" | "L" if in_reader => Some(Command::TabNext),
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
        "阅读",
        &[
            ("J / ↓", "列表下一项；阅读页下一篇"),
            ("K / ↑", "列表上一项；阅读页上一篇"),
            ("L / →", "列表打开所选；阅读页下一栏（摘要 → 全文 → 原网页）"),
            ("H / ←", "阅读页上一栏；已在第一栏或子页面时返回"),
            ("Enter / O", "打开文章"),
            ("Shift+O / V", "打开原文 ↗，确认后跳到外站"),
            ("Esc / Backspace", "返回列表或关闭浮层"),
            ("M", "标为已读或未读"),
            ("B / S", "加入或取消书签"),
            ("C", "复制链接"),
            ("[ / ] / Tab", "切换中文摘要与原文·译文"),
        ],
    ),
    (
        "视图",
        &[
            ("1", "推荐"),
            ("2", "主题"),
            ("3", "待办"),
            ("4", "设置"),
            ("/ 或 ⌘K", "聚焦搜索"),
            ("R 或 ⌘R", "立即同步"),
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
        assert_eq!(command_for(&text("l"), none, false, true), Some(Command::TabNext));
        assert_eq!(command_for(&text("h"), none, false, true), Some(Command::Back));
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
        assert_eq!(command_for(&text("?"), none, false, false), Some(Command::ToggleShortcuts));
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
