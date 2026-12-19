//! Chinese source labels used on chips, cards, and the reader.

pub fn source_label(key: &str) -> String {
    match key {
        "links" => "链接库".into(),
        "hn" => "Hacker News".into(),
        "x" => "X".into(),
        "wechat" => "公众号".into(),
        "substack" => "Substack".into(),
        "youtube" | "yt" => "YouTube".into(),
        "video" => "视频".into(),
        "podcast" => "播客".into(),
        "monitor" => "监测".into(),
        "collison" => "Collison".into(),
        "" => String::new(),
        other => other.to_string(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_source_keys_to_chinese_labels() {
        assert_eq!(source_label("links"), "链接库");
        assert_eq!(source_label("hn"), "Hacker News");
        assert_eq!(source_label("wechat"), "公众号");
        assert_eq!(source_label("youtube"), "YouTube");
        assert_eq!(kind_label("series"), "在追");
        assert_eq!(kind_label("book"), "读书");
    }
}
