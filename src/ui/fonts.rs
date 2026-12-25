//! Typefaces per platform. Windows ships no Chinese serif that reads well on
//! screen (its only choice is SimSun), so everything there is sans-serif.
use rune::Family;

pub(super) struct Fonts {
    /// CSS-style list, tried in order for each cluster.
    pub sans: &'static str,
    pub mono: &'static str,
    pub heading: Family,
    pub code: Family,
    /// Chinese faces have no italic, so Windows would only shear the glyphs.
    pub italic_lead: bool,
}

/// Segoe has no Chinese glyphs, so it can lead: Latin and digits stop there and
/// Chinese falls through to YaHei. Listing YaHei first would give it both.
/// "Segoe UI Variable" picks its Text or Display cut from the font size and
/// exists from Windows 11; "Segoe UI" covers Windows 10.
const WINDOWS: Fonts = Fonts {
    sans: "Segoe UI Variable, Segoe UI, Microsoft YaHei UI, Microsoft YaHei, Noto Sans CJK SC, Noto Sans SC, Inter",
    // Rune reads this as Cascadia Mono, then Consolas, then Courier New.
    mono: "ui-monospace",
    heading: Family::Sans,
    code: Family::Mono,
    italic_lead: false,
};

const DEFAULT: Fonts = Fonts {
    sans: "WenQuanYi Micro Hei, PingFang SC, Hiragino Sans GB, Microsoft YaHei UI, Microsoft YaHei, Noto Sans CJK SC, Noto Sans SC, Droid Sans Fallback, Inter",
    mono: "ui-monospace",
    heading: Family::Named("Songti SC, SimSun, Noto Serif CJK SC, Noto Serif SC"),
    code: Family::Sans,
    italic_lead: true,
};

pub(super) const FONTS: Fonts = if cfg!(windows) { WINDOWS } else { DEFAULT };

#[cfg(test)]
mod tests {
    use super::*;

    fn at(list: &str, name: &str) -> usize {
        list.split(", ").position(|f| f == name).unwrap_or_else(|| panic!("{name} missing from {list}"))
    }

    #[test]
    fn windows_tries_segoe_before_yahei_and_uses_no_serif() {
        let order = ["Segoe UI Variable", "Segoe UI", "Microsoft YaHei UI", "Microsoft YaHei", "Noto Sans CJK SC"];
        for pair in order.windows(2) {
            assert!(at(WINDOWS.sans, pair[0]) < at(WINDOWS.sans, pair[1]), "{pair:?}");
        }
        assert_eq!(at(WINDOWS.sans, order[0]), 0);
        assert_eq!(WINDOWS.heading, Family::Sans);
        assert_eq!(WINDOWS.code, Family::Mono);
        assert_eq!((WINDOWS.italic_lead, DEFAULT.italic_lead), (false, true));
    }

    #[test]
    fn macos_keeps_pingfang_text_and_songti_headings() {
        assert!(at(DEFAULT.sans, "PingFang SC") < at(DEFAULT.sans, "Hiragino Sans GB"));
        assert!(!DEFAULT.sans.contains("Segoe"));
        assert_eq!(DEFAULT.mono, "ui-monospace");
        assert_eq!(DEFAULT.heading, Family::Named("Songti SC, SimSun, Noto Serif CJK SC, Noto Serif SC"));
        assert_eq!(DEFAULT.code, Family::Sans);
        let (own, other) = if cfg!(windows) { (WINDOWS, DEFAULT) } else { (DEFAULT, WINDOWS) };
        assert_eq!(FONTS.sans, own.sans);
        assert_ne!(FONTS.sans, other.sans);
    }

    /// Runs on Windows only: checks which installed face each piece of text really gets.
    #[cfg(windows)]
    #[test]
    fn text_resolves_to_segoe_yahei_and_a_monospace() {
        use rune::{col, text, Env, PaintCommand, Runtime, TextStyle};

        const BODY: TextStyle = TextStyle::new(14.0, 400.0);
        const HEADING: TextStyle = TextStyle::new(28.0, 650.0).family(FONTS.heading);
        const CODE: TextStyle = TextStyle::new(14.0, 400.0).family(FONTS.code);
        const SEGOE: &[&str] = &["Segoe UI Variable", "Segoe UI"];
        const YAHEI: &[&str] = &["Microsoft YaHei UI", "Microsoft YaHei"];
        const FIXED: &[&str] = &["Cascadia Mono", "Consolas"];
        const CASES: [(&str, &str, TextStyle, &[&str]); 6] = [
            ("body-latin", "Daily Feed 2026", BODY, SEGOE),
            ("body-han", "每日推荐，读完再走。", BODY, YAHEI),
            ("heading-latin", "Daily Feed 2026", HEADING, SEGOE),
            ("heading-han", "每日推荐，读完再走。", HEADING, YAHEI),
            ("code-latin", "let n = 2026;", CODE, FIXED),
            ("code-han", "每日推荐", CODE, YAHEI),
        ];
        let mut rt = Runtime::new(
            (),
            |_, _| CASES.iter().fold(col(), |c, (key, s, font, _)| c.child(text(*s).key(*key).font(*font))),
            (800.0, 400.0),
            Env::new(false, 1.0),
        );
        rt.set_font_families(FONTS.sans, FONTS.mono);
        // Rune loads some faces after the first frame.
        for _ in 0..40 {
            rt.frame(0.016);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let frame = rt.frame_snapshot(0.016);
        let installed = rune::text::installed_families();
        for (key, _, _, expected) in CASES {
            // Reduced Windows images can lack the Chinese or monospace fonts.
            let available: Vec<&str> = expected.iter().copied().filter(|n| installed.iter().any(|f| f.name() == *n)).collect();
            if available.is_empty() {
                eprintln!("{key}: skipped, none of {expected:?} is installed");
                continue;
            }
            let got = frame.snapshot.commands.iter().find_map(|c| match c {
                PaintCommand::Text(r) if r.key.as_deref() == Some(key) => Some(r.resolved_family.to_string()),
                _ => None,
            });
            // YaHei UI is preferred, but a parallel Wine suite can still land on YaHei.
            // Either face is the Chinese sans the reader is meant to use.
            assert!(
                got.as_deref().is_some_and(|name| available.contains(&name)),
                "{key}: {got:?} not in {available:?}"
            );
        }
    }
}
