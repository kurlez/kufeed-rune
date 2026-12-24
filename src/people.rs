//! `/people.json` 观点数据：话题、作者与观点条目。

use std::collections::HashMap;

use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeopleDoc {
    pub topics: Vec<PeopleTopic>,
    pub people: Vec<Person>,
    pub items: Vec<PeopleItem>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeopleTopic {
    pub key: String,
    pub label: String,
    pub emoji: String,
    pub desc: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub zh: String,
    pub bio: String,
    pub x: String,
    pub site: String,
    pub avatar: String,
    pub n: i64,
    pub latest: String,
    pub summary: String,
    pub views: HashMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeopleItem {
    pub id: String,
    pub person: String,
    pub date: String,
    pub kind: String,
    pub title: String,
    pub gist: String,
    pub topics: Vec<String>,
    pub url: String,
    pub fid: String,
    pub in_feed: String,
}

pub fn parse_people(text: &str) -> Result<PeopleDoc, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    parse_people_value(&v)
}

pub fn parse_people_value(v: &Value) -> Result<PeopleDoc, String> {
    let mut doc = PeopleDoc::default();
    if let Some(Value::Array(topics)) = v.get("topics") {
        for t in topics {
            let key = str_field(t, &["key", "id"]);
            if key.is_empty() {
                continue;
            }
            doc.topics.push(PeopleTopic {
                key,
                label: str_field(t, &["label", "title"]),
                emoji: str_field(t, &["emoji"]),
                desc: str_field(t, &["desc", "description"]),
            });
        }
    }
    if let Some(Value::Array(people)) = v.get("people") {
        for p in people {
            let id = str_field(p, &["id"]);
            if id.is_empty() {
                continue;
            }
            let mut views = HashMap::new();
            if let Some(Value::Object(map)) = p.get("views") {
                for (k, val) in map {
                    if let Some(text) = val.as_str() {
                        views.insert(k.clone(), text.to_string());
                    }
                }
            }
            doc.people.push(Person {
                id,
                name: str_field(p, &["name"]),
                zh: str_field(p, &["zh"]),
                bio: str_field(p, &["bio"]),
                x: str_field(p, &["x"]),
                site: str_field(p, &["site"]),
                avatar: str_field(p, &["avatar"]),
                n: p.get("n").and_then(Value::as_i64).unwrap_or(0),
                latest: str_field(p, &["latest"]),
                summary: str_field(p, &["summary"]),
                views,
            });
        }
    }
    if let Some(Value::Array(items)) = v.get("items") {
        for it in items {
            let id = str_field(it, &["id"]);
            if id.is_empty() {
                continue;
            }
            doc.items.push(PeopleItem {
                id,
                person: str_field(it, &["p", "person", "author"]),
                date: str_field(it, &["date"]),
                kind: str_field(it, &["kind", "type"]),
                title: str_field(it, &["title"]),
                gist: str_field(it, &["gist", "takeaway"]),
                topics: string_list(it, "topics"),
                url: str_field(it, &["url"]),
                fid: str_field(it, &["fid"]),
                in_feed: str_field(it, &["in"]),
            });
        }
    }
    if doc.people.is_empty() && doc.items.is_empty() {
        return Err("观点数据是空的".into());
    }
    Ok(doc)
}

pub fn feed_id(item: &PeopleItem) -> String {
    if !item.fid.is_empty() {
        return item.fid.clone();
    }
    let raw = item.in_feed.trim();
    if let Some(rest) = raw.strip_prefix("#read=") {
        return rest.split('&').next().unwrap_or("").to_string();
    }
    String::new()
}

impl PeopleDoc {
    pub fn filtered_items(&self, topic: &str, person: &str) -> Vec<&PeopleItem> {
        self.items
            .iter()
            .filter(|it| topic.is_empty() || it.topics.iter().any(|t| t == topic))
            .filter(|it| person.is_empty() || it.person == person)
            .collect()
    }

    pub fn person(&self, id: &str) -> Option<&Person> {
        self.people.iter().find(|p| p.id == id)
    }
}

fn str_field(v: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(Value::as_str) {
            return s.to_string();
        }
    }
    String::new()
}

fn string_list(v: &Value, key: &str) -> Vec<String> {
    match v.get(key) {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect(),
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_topics_people_and_items() {
        let doc = parse_people(include_str!("../tests/fixtures/web/people.json")).unwrap();
        assert_eq!(doc.topics.len(), 9);
        assert!(doc.people.iter().any(|p| p.id == "ben-thompson"));
        assert!(!doc.items.is_empty());
        let person = doc.person("ben-thompson").unwrap();
        assert!(!person.summary.is_empty());
        assert!(person.views.contains_key("compute") || !person.views.is_empty());
        let filtered = doc.filtered_items("ai-business", "");
        assert!(filtered.iter().all(|it| it.topics.iter().any(|t| t == "ai-business")));
    }
}
