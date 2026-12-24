use super::*;
use crate::paths::fnv_key;
use crate::reader::{ImgRef, PubIndex};
use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;

// Markdown looks images up by the literal source. The disk cache instead uses
// an absolute URL, or img:<key> for a packed reader image.
type ImageSources = Vec<(String, String)>;

pub(crate) fn reader_images(base: &str, body: &str) -> ImageSources {
    if !body.contains("![") && !body.contains("<img") && !body.contains("<IMG") {
        return Vec::new();
    }
    // A full document is often used for sync, first paint and the completion
    // callback. Store only references, not copies of the article itself.
    static CACHE: Mutex<VecDeque<(String, ImageSources)>> = Mutex::new(VecDeque::new());
    let hash = format!("{base}:{}", fnv_key(body));
    if let Ok(cache) = CACHE.lock() {
        if let Some((_, images)) = cache.iter().find(|(k, _)| k == &hash) {
            return images.clone();
        }
    }

    let mut images = Vec::new();
    let mut add = |src: &str, markdown: bool| {
        let src = src.trim();
        if src.is_empty() || src.starts_with("data:") || src.starts_with("blob:") {
            return;
        }
        let disk_key = if src.starts_with("img:") {
            src.to_owned()
        } else if markdown && !src.contains(['/', '.', ':']) {
            format!("img:{src}")
        } else {
            absolute_url(base, src)
        };
        images.push((src.to_owned(), disk_key));
    };
    if crate::html::looks_like_html(body) {
        let fragment = scraper::Html::parse_fragment(body);
        let selector = scraper::Selector::parse("img").unwrap();
        for img in fragment.select(&selector) {
            if let Some(key) = img.attr("data-k").filter(|k| !k.is_empty()) {
                add(&format!("img:{key}"), false);
            } else if let Some(src) = img.attr("src") {
                add(src, false);
            }
        }
    } else {
        for src in markdown_image_srcs(body) {
            add(&src, true);
        }
    }
    images.sort_unstable();
    images.dedup();
    if let Ok(mut cache) = CACHE.lock() {
        cache.push_front((hash, images.clone()));
        cache.truncate(64);
    }
    images
}

enum ImageJob {
    Single(String),
    Shard(i64, Vec<(String, ImgRef)>),
}

pub(super) fn cache_images_parallel(
    client: &Client,
    db: &Db,
    id: &str,
    bodies: &[String],
    image_max: u64,
    pub_index: Option<&PubIndex>,
    role: &str,
) {
    let mut jobs = Vec::new();
    let mut seen = HashSet::new();
    let mut shards: HashMap<i64, Vec<(String, ImgRef)>> = HashMap::new();
    for body in bodies {
        for (_, url) in reader_images(&client.base, body) {
            if !seen.insert(url.clone()) || db.has_image(&fnv_key(&url)).unwrap_or(false) {
                continue;
            }
            if let Some(key) = url.strip_prefix("img:").filter(|_| is_admin(role)) {
                let img = pub_index
                    .and_then(|index| index.imgs.get(key))
                    .cloned()
                    .or_else(|| db.image_index(key).ok().flatten());
                if let Some(img) = img {
                    shards.entry(img.shard).or_default().push((url, img));
                    continue;
                }
            }
            jobs.push(ImageJob::Single(url));
        }
    }
    jobs.extend(
        shards
            .into_iter()
            .map(|(shard, images)| ImageJob::Shard(shard, images)),
    );
    run_jobs(client, db, id, &jobs, image_max);
}

fn run_jobs(client: &Client, db: &Db, id: &str, jobs: &[ImageJob], image_max: u64) {
    if jobs.is_empty() {
        return;
    }
    let run = |db: &Db, chunk: &[ImageJob]| {
        let mut worker = client.clone();
        for job in chunk {
            match job {
                ImageJob::Single(url) => {
                    let _ = fetch_one(&mut worker, db, id, url, image_max);
                }
                ImageJob::Shard(shard, refs) => {
                    let bytes = image_shard(&mut worker, db, *shard, refs);
                    for (url, img) in refs {
                        if let Some(slice) = bytes
                            .as_deref()
                            .and_then(|b| crate::reader::slice_image(b, img).ok())
                        {
                            if !slice.is_empty() {
                                let _ = db.put_image(url, slice, image_max);
                                continue;
                            }
                        }
                        let _ = fetch_one(&mut worker, db, id, url, image_max);
                    }
                }
            }
        }
    };
    if jobs.len() == 1 {
        run(db, jobs);
        return;
    }
    let home = &db.home;
    std::thread::scope(|scope| {
        for chunk in jobs.chunks(jobs.len().div_ceil(6)) {
            let run = &run;
            scope.spawn(move || {
                if let Ok(db) = Db::open(home) {
                    run(&db, chunk);
                }
            });
        }
    });
}

fn image_shard(
    client: &mut Client,
    db: &Db,
    shard: i64,
    refs: &[(String, ImgRef)],
) -> Option<Vec<u8>> {
    // Foreground reader and background prefetch can request the same pack
    // concurrently. Serialize cache misses for that shard, not all images.
    let name = format!("i{shard}.bin");
    let lock = loading::resource_lock(db, &name);
    let _guard = lock.lock().unwrap_or_else(|err| err.into_inner());
    let valid = |bytes: &[u8]| {
        refs.iter()
            .all(|(_, image)| crate::reader::slice_image(bytes, image).is_ok())
    };
    if let Some(bytes) = cache_read(db, &name).filter(|data| valid(data)) {
        return Some(bytes);
    }
    let resp = client.call("GET", &format!("/read/{name}"), None).ok()?;
    if resp.status >= 400 || !valid(&resp.bytes) {
        return None;
    }
    cache_write(db, &name, &resp.bytes);
    Some(resp.bytes)
}

fn fetch_one(
    client: &mut Client,
    db: &Db,
    id: &str,
    cache_url: &str,
    image_max: u64,
) -> Result<(), String> {
    let key = fnv_key(cache_url);
    let lock = loading::resource_lock(db, &format!("image:{key}"));
    let _guard = lock.lock().unwrap_or_else(|err| err.into_inner());
    if db.has_image(&key).unwrap_or(false) {
        return Ok(());
    }
    let path = if let Some(key) = cache_url.strip_prefix("img:") {
        let params = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("img", key)
            .append_pair("id", id)
            .finish();
        format!("/api/fulltext?{params}")
    } else {
        cache_url.to_string()
    };
    let resp = client.call("GET", &path, None).map_err(|e| e.to_string())?;
    if resp.status >= 400 || !looks_like_image(&resp.bytes, &resp.content_type) {
        return Err("不是图片".into());
    }
    db.put_image(cache_url, &resp.bytes, image_max)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn fetch_image(
    client: &mut Client,
    db: &Db,
    path_or_url: &str,
    image_max: u64,
) -> Result<(), String> {
    let url = absolute_url(&client.base, path_or_url);
    fetch_one(client, db, "", &url, image_max)
}

pub(crate) fn warm_poster_urls(client: &Client, db: &Db, urls: &[String], image_max: u64) {
    let jobs: Vec<_> = urls.iter().cloned().map(ImageJob::Single).collect();
    run_jobs(client, db, "", &jobs, image_max);
}

pub fn cache_posters(
    client: &mut Client,
    db: &Db,
    limit: usize,
    image_max: u64,
    stats: &mut SyncStats,
) -> Result<(), String> {
    let paths = db.poster_paths(limit).map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    let mut jobs = Vec::new();
    for path in paths {
        let url = absolute_url(&client.base, &path);
        if !seen.insert(url.clone()) || db.has_image(&fnv_key(&url)).unwrap_or(false) {
            stats.skipped += 1;
        } else {
            jobs.push(ImageJob::Single(url));
        }
    }
    run_jobs(client, db, "", &jobs, image_max);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{
        mock::{spawn, HttpResp},
        CookieJar,
    };
    use std::sync::Arc;

    #[test]
    fn one_pack_per_shard_and_missing_images_recover_offline() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let log = hits.clone();
        let server = spawn(move |req| {
            log.lock().unwrap().push(req.path.clone());
            HttpResp::bytes(200, "application/octet-stream", b"GIF87aGIF89a".to_vec())
        });
        let home =
            std::env::temp_dir().join(format!("df-images-{}-{}", std::process::id(), now_ms()));
        let db = Db::open(&home).unwrap();
        let client = Client::new(&server.url, CookieJar::default()).unwrap();
        let index = crate::reader::parse_pub(
            r#"{"imgs":{"a":[1,0,6,100,150,"g"],"b":[1,6,6,300,200,"g"]}}"#,
        )
        .unwrap();
        db.put_image_indexes(&index.imgs).unwrap();
        db.put_image_indexes(&index.imgs).unwrap();
        assert_eq!(db.image_index("a").unwrap().unwrap().width, 100.0);
        let bodies = [
            r#"<p><img data-k="a"/><img data-k="b"/></p>"#.to_string(),
            "![重复](img:a)".to_string(),
        ];
        cache_write(&db, "i1.bin", b"broken");
        cache_images_parallel(&client, &db, "id01", &bodies, 10000, Some(&index), "admin");
        let path = db.image_path(&fnv_key("img:a"));
        assert_eq!(std::fs::read(&path).unwrap(), b"GIF87a");
        assert_eq!(
            std::fs::read(db.image_path(&fnv_key("img:b"))).unwrap(),
            b"GIF89a"
        );
        std::fs::write(&path, b"").unwrap();
        cache_images_parallel(&client, &db, "id01", &bodies, 10000, None, "admin");
        assert_eq!(std::fs::read(&path).unwrap(), b"GIF87a");
        assert_eq!(hits.lock().unwrap().as_slice(), ["/read/i1.bin"]);
        drop(db);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn posters_and_reader_images_reuse_identical_sources() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let log = hits.clone();
        let server = spawn(move |req| {
            log.lock().unwrap().push(req.path.clone());
            HttpResp::bytes(200, "image/gif", b"GIF87a".to_vec())
        });
        let home =
            std::env::temp_dir().join(format!("df-posters-{}-{}", std::process::id(), now_ms()));
        let db = Db::open(&home).unwrap();
        let feed = parse_feed(
            r#"{"items":[
            {"id":"id03","title":"3","thumb":"thumb.png","poster":"skip.png"},
            {"id":"id02","title":"2","image":"one.png"},
            {"id":"id01","title":"1","poster":"thumb.png"},
            {"id":"id00","title":"0","poster":"outside.png"}
        ]}"#,
        )
        .unwrap();
        db.replace_feed(&feed).unwrap();
        assert_eq!(
            db.poster_paths(3).unwrap(),
            ["thumb.png", "one.png", "thumb.png"]
        );
        let mut client = Client::new(&server.url, CookieJar::default()).unwrap();
        let mut stats = SyncStats::default();
        let bodies = [
            r#"<p><img src="/one.png"/><img data-k="abc" src="skip.png"/></p>"#.into(),
            "![图](img:abc) ![另一张](thumb.png)".into(),
        ];
        for _ in 0..2 {
            cache_posters(&mut client, &db, 3, 10000, &mut stats).unwrap();
            cache_images_parallel(&client, &db, "id01", &bodies, 10000, None, "member");
        }
        let mut requests = hits.lock().unwrap().clone();
        requests.sort();
        assert_eq!(
            requests,
            ["/api/fulltext?img=abc&id=id01", "/one.png", "/thumb.png"]
        );
        assert!(db.has_image(&fnv_key("img:abc")).unwrap());
        drop(db);
        let _ = std::fs::remove_dir_all(home);
    }
}
