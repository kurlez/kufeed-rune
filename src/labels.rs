//! Chinese source labels used on chips, cards, and the reader.

pub fn source_label(key: &str) -> String {
    let normalized = key.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "links" => "链接库".into(),
        "hn" | "hackernews" | "hacker-news" => "Hacker News".into(),
        "x" | "twitter" => "X".into(),
        "wechat" | "mp" => "公众号".into(),
        "substack" => "Substack".into(),
        "youtube" | "yt" => "YouTube".into(),
        "video" | "x-video" | "xvideo" => "视频".into(),
        "podcast" => "播客".into(),
        "monitor" => "监测".into(),
        "collison" => "Collison".into(),
        "" => String::new(),
        _ => {
            // Never leak a raw English source key when a known alias exists.
            if key.trim().chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                match normalized.as_str() {
                    other if other.contains("video") => "视频".into(),
                    other if other.contains("podcast") => "播客".into(),
                    _ => key.trim().to_string(),
                }
            } else {
                key.trim().to_string()
            }
        }
    }
}

pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "article" => "文章",
        "video" => "视频",
        "podcast" => "播客",
        "post" => "帖子",
        "series" => "在追",
        "book" => "读书",
        _ => "内容",
    }
}

pub fn kind_matches(kind: &str, filter: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    match filter {
        "article" => kind == "article" || kind.is_empty(),
        other => kind == other,
    }
}

/// Unique metadata pills: source, then category/kind only when they add a new label.
pub fn header_pills(source: &str, category: &str, kind: &str) -> Vec<String> {
    let mut out = Vec::new();
    push_unique(&mut out, &source_label(source));
    push_unique(&mut out, category.trim());
    push_unique(&mut out, kind_label(kind));
    out
}

fn push_unique(out: &mut Vec<String>, label: &str) {
    let label = label.trim();
    if label.is_empty() {
        return;
    }
    if out.iter().any(|seen| seen.eq_ignore_ascii_case(label) || seen == label) {
        return;
    }
    out.push(label.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_source_keys_to_chinese_labels() {
        assert_eq!(source_label("links"), "链接库");
        assert_eq!(source_label("hn"), "Hacker News");
        assert_eq!(source_label("wechat"), "公众号");
        assert_eq!(source_label("youtube"), "YouTube");
        assert_eq!(source_label("video"), "视频");
        assert_eq!(source_label("VIDEO"), "视频");
        assert_eq!(kind_label("series"), "在追");
        assert_eq!(kind_label("book"), "读书");
    }

    #[test]
    fn header_pills_drop_duplicate_source_and_kind() {
        assert_eq!(
            header_pills("hn", "Hacker News", "article"),
            vec!["Hacker News".to_string(), "文章".to_string()]
        );
        assert_eq!(
            header_pills("video", "视频", "video"),
            vec!["视频".to_string()]
        );
    }
}
