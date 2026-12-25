//! The feed can publish one article under two ids, for example after it was
//! collected twice. Show one of them and treat the other ids as aliases.
//! Matching is conservative: hiding a distinct article is worse than showing
//! the same one twice.
use std::collections::HashMap;

use crate::model::Item;

const TRACKING: &[&str] = &[
    "fbclid", "gclid", "igshid", "mc_cid", "mc_eid", "ref", "ref_src", "ref_url", "si", "spm", "chksm", "scene",
    "sessionid", "share_token", "source_impression_id",
];

/// A stable key for links that lead to the same page. Bare home pages say
/// nothing about the article, so they have no key.
pub fn url_key(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw.trim()).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
    let mut host = url.host_str()?.to_ascii_lowercase();
    for prefix in ["www.", "m.", "mobile."] {
        if let Some(rest) = host.strip_prefix(prefix).filter(|rest| rest.contains('.')) {
            host = rest.to_owned();
        }
    }
    if let Some(id) = post_id(&host, &url) {
        return Some(format!("x.com/status/{id}"));
    }
    if let Some(port) = url.port() {
        host.push_str(&format!(":{port}"));
    }
    let path = url.path().trim_end_matches('/');
    let mut query: Vec<_> = url
        .query_pairs()
        .filter(|(k, _)| !k.starts_with("utm_") && !TRACKING.contains(&k.as_ref()))
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    query.sort();
    // Some sites route by fragment, so keep one that looks like a path.
    let fragment = url.fragment().filter(|f| f.starts_with('/') || f.starts_with('!')).unwrap_or("");
    if path.is_empty() && query.is_empty() && fragment.is_empty() {
        return None;
    }
    Some(format!("{host}{path}?{}#{fragment}", query.join("&")))
}

fn post_id(host: &str, url: &url::Url) -> Option<String> {
    if !matches!(host, "x.com" | "twitter.com") {
        return None;
    }
    let mut parts = url.path_segments()?.skip_while(|part| *part != "status").skip(1);
    parts.next().filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).map(str::to_owned)
}

fn title_key(title: &str) -> String {
    title.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Every reason to consider two items the same article.
fn keys(item: &Item) -> Vec<String> {
    let title = title_key(&item.title);
    let mut keys = Vec::new();
    if let Some(url) = url_key(&item.url) {
        if url.starts_with("x.com/status/") {
            keys.push(format!("post\n{}\n{url}", item.kind));
        } else if !title.is_empty() {
            keys.push(format!("page\n{}\n{url}\n{title}", item.kind));
        }
    }
    // Different links need every other field to agree, never just a headline.
    let fields = [&item.author, &item.source, &item.date, &item.takeaway];
    if !title.is_empty() && fields.iter().all(|field| !field.trim().is_empty()) {
        let fields = fields.map(|field| field.trim()).join("\n");
        keys.push(format!("text\n{}\n{title}\n{fields}", item.kind));
    }
    keys
}

/// Map each hidden id to the id that stays visible. The choice depends only on
/// the feed itself, so repeated syncs and different devices agree.
pub fn aliases(items: &[Item]) -> HashMap<String, String> {
    let mut group: Vec<usize> = (0..items.len()).collect();
    fn root(group: &mut [usize], mut i: usize) -> usize {
        while group[i] != i {
            group[i] = group[group[i]];
            i = group[i];
        }
        i
    }
    let mut seen = HashMap::new();
    for (i, item) in items.iter().enumerate() {
        for key in keys(item) {
            let first = *seen.entry(key).or_insert(i);
            let (a, b) = (root(&mut group, first), root(&mut group, i));
            group[b] = a;
        }
    }
    // Prefer the entry with most reader versions, then the newest.
    let rank = |i: usize| {
        let item = &items[i];
        (item.read_tabs.len(), &item.date, std::cmp::Reverse(&item.id))
    };
    let mut best = HashMap::new();
    for i in 0..items.len() {
        let slot = best.entry(root(&mut group, i)).or_insert(i);
        if rank(i) > rank(*slot) {
            *slot = i;
        }
    }
    let mut out = HashMap::new();
    for i in 0..items.len() {
        let winner = &items[best[&root(&mut group, i)]].id;
        if winner != &items[i].id {
            out.insert(items[i].id.clone(), winner.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, title: &str, url: &str) -> Item {
        Item { id: id.into(), title: title.into(), url: url.into(), kind: "article".into(), ..Item::default() }
    }

    #[test]
    fn links_to_one_page_share_a_key_and_distinct_pages_do_not() {
        for (a, b) in [
            ("https://twitter.com/jeremyphoward/status/2135899855835?s=20", "https://x.com/i/web/status/2135899855835"),
            ("http://www.example.test/post/?utm_source=x&b=2&a=1", "https://example.test/post?a=1&b=2#part"),
            ("https://m.example.test/a", "https://example.test/a/"),
        ] {
            assert_eq!(url_key(a), url_key(b), "{a}");
            assert!(url_key(a).is_some());
        }
        for (a, b) in [
            ("https://x.com/a/status/1", "https://x.com/a/status/2"),
            ("https://mp.weixin.qq.com/s?__biz=A&mid=1&idx=1", "https://mp.weixin.qq.com/s?__biz=A&mid=1&idx=2"),
            ("https://example.test/#/a", "https://example.test/#/b"),
            ("https://example.test/Case", "https://example.test/case"),
            ("https://example.test:81/a", "https://example.test/a"),
        ] {
            assert_ne!(url_key(a), url_key(b), "{a}");
        }
        for empty in ["", "not a link", "javascript:alert(1)", "https://example.test/", "https://www.example.test"] {
            assert_eq!(url_key(empty), None);
        }
    }

    #[test]
    fn only_the_same_article_is_folded() {
        let same = [item("a", "标题：一", "https://example.test/a"), item("b", "标题 一", "https://www.example.test/a/")];
        assert_eq!(aliases(&same).len(), 1);
        for other in [
            item("b", "另一个标题", "https://example.test/a"),
            item("b", "标题：一", "https://example.test/b"),
            item("b", "标题：一", ""),
            Item { kind: "video".into(), ..item("b", "标题：一", "https://example.test/a") },
        ] {
            assert!(aliases(&[item("a", "标题：一", "https://example.test/a"), other]).is_empty());
        }
        let digest = |id: &str, date: &str| Item {
            author: "甲".into(),
            source: "links".into(),
            takeaway: "要点".into(),
            date: date.into(),
            ..item(id, "每周通讯", &format!("https://example.test/{id}"))
        };
        assert!(aliases(&[digest("a", "2026-12-01"), digest("b", "2026-12-08")]).is_empty());
        assert_eq!(aliases(&[digest("a", "2026-12-01"), digest("b", "2026-12-01")]).len(), 1);
    }

    #[test]
    fn the_most_complete_entry_wins_regardless_of_feed_order() {
        let link = "https://x.com/jeremyphoward/status/2135899855835";
        let mut items = vec![
            item("c", "旧标题", link),
            Item { read_tabs: vec!["sum".into(), "full".into()], ..item("a", "标题", link) },
            Item { read_tabs: vec!["sum".into()], ..item("b", "标题", link) },
            item("z", "无关", "https://example.test/z"),
        ];
        let expected = HashMap::from([("b".to_owned(), "a".to_owned()), ("c".to_owned(), "a".to_owned())]);
        assert_eq!(aliases(&items), expected);
        items.reverse();
        assert_eq!(aliases(&items), expected);
    }
}
