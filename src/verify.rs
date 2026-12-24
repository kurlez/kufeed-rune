//! Full-corpus verification for a local 每日推荐 data directory.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::html::{looks_like_html, parse_html};
use crate::model::{parse_feed, parse_topics_doc};
use crate::people::parse_people;
use crate::reader::{decrypt_shard, parse_pub};

#[derive(Clone, Debug, Default)]
pub struct CorpusReport {
    pub items_ok: usize,
    pub topics_ok: usize,
    pub people_ok: usize,
    pub viewpoints_ok: usize,
    pub tabs_ok: usize,
    pub tabs_expected: usize,
    pub avg_text_preservation_pct: f32,
    pub images_indexed: usize,
    pub shards_ok: usize,
}

impl CorpusReport {
    pub fn render(&self) -> String {
        format!(
            "items_ok={}\ntopics_ok={}\npeople_ok={}\nviewpoints_ok={}\ntabs_ok={}\ntabs_expected={}\navg_text_preservation_pct={:.2}\nimages_indexed={}\nshards_ok={}\n",
            self.items_ok,
            self.topics_ok,
            self.people_ok,
            self.viewpoints_ok,
            self.tabs_ok,
            self.tabs_expected,
            self.avg_text_preservation_pct,
            self.images_indexed,
            self.shards_ok
        )
    }
}

pub fn verify_corpus(dir: &Path) -> Result<CorpusReport, String> {
    let mut report = CorpusReport::default();
    let items_path = first_existing(dir, &["items.json", "kz/items.json", "feed.json"]);
    let feed = if let Some(path) = items_path {
        parse_feed(&read_to_string(&path)?)?
    } else {
        return Err("缺少 items.json".into());
    };
    report.items_ok = feed.items.iter().filter(|it| !it.id.is_empty() && !it.title.is_empty()).count();

    if let Some(path) = first_existing(dir, &["topics.json", "kz/topics.json"]) {
        let topics = parse_topics_doc(&read_to_string(&path)?)?;
        report.topics_ok = topics.len();
    } else {
        report.topics_ok = feed.topics.len();
    }

    if let Some(path) = first_existing(dir, &["people.json"]) {
        let people = parse_people(&read_to_string(&path)?)?;
        report.people_ok = people.people.len();
        report.viewpoints_ok = people.items.len();
    }

    let mut html_scores = Vec::new();
    if let Some(path) = first_existing(dir, &["read/pub.json", "pub.json"]) {
        let pub_index = parse_pub(&read_to_string(&path)?)?;
        report.images_indexed = pub_index.imgs.len();
        for item in pub_index.items.values() {
            if let Some(sum) = &item.sum {
                report.tabs_expected += 1;
                if score_html(&sum.html, &mut html_scores) {
                    report.tabs_ok += 1;
                }
            }
        }
        let key = std::env::var("DAILY_FEED_READER_KEY").unwrap_or_default();
        if !key.is_empty() {
            for n in 0..16 {
                let shard_path = dir.join(format!("read/g{n}.bin"));
                if !shard_path.exists() {
                    continue;
                }
                let bytes = std::fs::read(&shard_path).map_err(|e| e.to_string())?;
                let plain = decrypt_shard(&bytes, &key)?;
                let v: Value = serde_json::from_slice(&plain).map_err(|e| e.to_string())?;
                if let Some(Value::Object(map)) = Some(&v) {
                    report.shards_ok += 1;
                    for entry in map.values() {
                        for tab in ["full", "web"] {
                            if let Some(doc) = entry.get(tab).and_then(crate::model::parse_reader_doc) {
                                report.tabs_expected += 1;
                                if score_html(&doc.html, &mut html_scores) {
                                    report.tabs_ok += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if html_scores.is_empty() {
        report.avg_text_preservation_pct = 100.0;
    } else {
        report.avg_text_preservation_pct =
            html_scores.iter().sum::<f32>() / html_scores.len() as f32;
    }
    Ok(report)
}

fn score_html(html: &str, scores: &mut Vec<f32>) -> bool {
    if html.trim().is_empty() {
        return false;
    }
    if !looks_like_html(html) {
        scores.push(100.0);
        return true;
    }
    let visible = parse_html(html).visible_text();
    let stripped = crate::html::extract_plain_html_text(html);
    let denom = stripped.chars().count().max(1) as f32;
    let pct = (visible.chars().count() as f32 / denom * 100.0).min(100.0);
    scores.push(pct);
    pct >= 90.0 && !visible.trim().is_empty()
}

fn first_existing(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    names.iter().map(|n| dir.join(n)).find(|p| p.exists())
}

fn read_to_string(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_corpus_reads_fixture_library() {
        let dir = Path::new("tests/fixtures/corpus");
        let report = verify_corpus(dir).unwrap();
        assert!(report.items_ok >= 2, "{report:?}");
        assert!(report.topics_ok >= 1, "{report:?}");
        assert!(report.people_ok >= 1, "{report:?}");
        assert!(report.viewpoints_ok >= 1, "{report:?}");
        assert!(report.tabs_ok >= 1, "{report:?}");
        assert!(report.avg_text_preservation_pct >= 90.0, "{report:?}");
        assert!(report.images_indexed >= 1, "{report:?}");
    }
}
