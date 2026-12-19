use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::paths::{now_ms, restrict_file};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub host_only: bool,
    pub expires: Option<i64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct CookieJar {
    pub cookies: Vec<Cookie>,
}

impl CookieJar {
    pub fn ingest(&mut self, set_cookie: &str, request_host: &str, https: bool) {
        let mut parts = set_cookie.split(';');
        let Some(nv) = parts.next() else { return };
        let Some((name, value)) = nv.split_once('=') else { return };
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let value = value.trim().to_string();
        let mut path = "/".to_string();
        let mut domain = request_host.to_string();
        let mut host_only = true;
        let mut secure = false;
        let mut expires = None;
        let mut max_age_zero = false;
        for part in parts {
            let part = part.trim();
            let (k, v) = part.split_once('=').unwrap_or((part, ""));
            let k = k.trim().to_ascii_lowercase();
            let v = v.trim();
            match k.as_str() {
                "path" if !v.is_empty() => path = v.to_string(),
                "domain" if !v.is_empty() => {
                    domain = v.trim_start_matches('.').to_ascii_lowercase();
                    host_only = false;
                }
                "secure" => secure = true,
                "max-age" => {
                    if let Ok(n) = v.parse::<i64>() {
                        if n <= 0 {
                            max_age_zero = true;
                        } else {
                            expires = Some(now_ms() + n * 1000);
                        }
                    }
                }
                _ => {}
            }
        }
        if name.starts_with("__Host-") {
            secure = true;
            path = "/".into();
            domain = request_host.to_ascii_lowercase();
            host_only = true;
        }
        if name.starts_with("__Secure-") {
            secure = true;
        }
        self.cookies.retain(|c| !(c.name == name && c.domain == domain && c.path == path));
        if max_age_zero {
            return;
        }
        if secure && !https && !is_loopback(request_host) {
            return;
        }
        self.cookies.push(Cookie {
            name: name.to_string(),
            value,
            domain: domain.to_ascii_lowercase(),
            path,
            secure,
            host_only,
            expires,
        });
    }

    pub fn header_for(&self, url: &Url) -> String {
        let host = url.host_str().unwrap_or("").to_ascii_lowercase();
        let path = if url.path().is_empty() { "/" } else { url.path() };
        let https = url.scheme() == "https";
        let now = now_ms();
        let mut parts = Vec::new();
        for c in &self.cookies {
            if let Some(exp) = c.expires {
                if exp <= now {
                    continue;
                }
            }
            if c.secure && !https && !is_loopback(&host) {
                continue;
            }
            let domain_ok = if c.host_only {
                host == c.domain
            } else {
                host == c.domain || host.ends_with(&format!(".{}", c.domain))
            };
            if !domain_ok {
                continue;
            }
            if !path_matches(path, &c.path) {
                continue;
            }
            parts.push(format!("{}={}", c.name, c.value));
        }
        parts.join("; ")
    }

    pub fn clear(&mut self) {
        self.cookies.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.cookies.is_empty()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            crate::paths::restrict_dir(parent);
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| e.to_string())?;
        restrict_file(path);
        Ok(())
    }

    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }
}

fn is_loopback(host: &str) -> bool {
    host == "127.0.0.1" || host == "localhost" || host == "::1"
}

fn path_matches(req: &str, cookie_path: &str) -> bool {
    if cookie_path == "/" {
        return true;
    }
    req == cookie_path || req.starts_with(&format!("{cookie_path}/")) || req.starts_with(cookie_path)
}

/// 与 `_auth.js` 的 `sameOrigin` 相同：GET/HEAD 放行；没有 Origin 放行；否则比较 host。
pub fn same_origin_allows(method: &str, origin: Option<&str>, host: &str, forwarded_host: Option<&str>) -> bool {
    if method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD") {
        return true;
    }
    let Some(origin) = origin else {
        return true;
    };
    let Ok(url) = Url::parse(origin) else {
        return false;
    };
    let got = browser_host(&url);
    let expect = forwarded_host.unwrap_or(host);
    !got.is_empty() && got == expect
}

fn browser_host(url: &Url) -> String {
    match (url.host_str(), url.port()) {
        (Some(h), Some(p)) => format!("{h}:{p}"),
        (Some(h), None) => h.to_string(),
        _ => String::new(),
    }
}

pub fn origin_pair(base: &str) -> Result<(String, String), String> {
    let url = Url::parse(base).map_err(|e| e.to_string())?;
    if url.host_str().is_none() {
        return Err("服务器地址缺少主机名".into());
    }
    if url.scheme() != "https" && url.scheme() != "http" {
        return Err("服务器地址必须是 http 或 https".into());
    }
    let origin = url.origin().ascii_serialization();
    if origin == "null" {
        return Err("服务器地址无法形成 Origin".into());
    }
    Ok((origin.clone(), format!("{origin}/")))
}

#[derive(Debug)]
pub enum ApiError {
    Network(String),
    Status { code: u16, body: String },
    Decode(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Network(s) => write!(f, "{s}"),
            ApiError::Status { code, body } => {
                if let Some(msg) = crate::model::error_message(body) {
                    write!(f, "{msg}")
                } else {
                    write!(f, "服务器返回 {code}")
                }
            }
            ApiError::Decode(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for ApiError {}

#[derive(Clone, Debug)]
pub struct RawResp {
    pub status: u16,
    pub body: String,
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub etag: String,
    pub last_modified: String,
}

fn shared_http() -> reqwest::blocking::Client {
    static HTTP: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    HTTP.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(25))
            .connect_timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::limited(8))
            .user_agent("DailyFeed/0.1 (native desktop)")
            .gzip(true)
            .pool_max_idle_per_host(8)
            .build()
            .expect("http client")
    })
    .clone()
}

#[derive(Clone)]
pub struct Client {
    pub base: String,
    http: reqwest::blocking::Client,
    pub jar: CookieJar,
}

impl Client {
    pub fn new(base: impl Into<String>, jar: CookieJar) -> Result<Self, ApiError> {
        let http = shared_http();
        let mut base = base.into();
        while base.ends_with('/') {
            base.pop();
        }
        origin_pair(&base).map_err(ApiError::Decode)?;
        Ok(Self { base, http, jar })
    }

    pub fn call(&mut self, method: &str, path_or_url: &str, body: Option<&[u8]>) -> Result<RawResp, ApiError> {
        self.call_conditional(method, path_or_url, body, "", "")
    }

    pub fn call_conditional(
        &mut self,
        method: &str,
        path_or_url: &str,
        body: Option<&[u8]>,
        etag: &str,
        last_modified: &str,
    ) -> Result<RawResp, ApiError> {
        let url = if path_or_url.starts_with("http://") || path_or_url.starts_with("https://") {
            path_or_url.to_string()
        } else if path_or_url.starts_with('/') {
            format!("{}{}", self.base, path_or_url)
        } else {
            format!("{}/{}", self.base, path_or_url)
        };
        let parsed = Url::parse(&url).map_err(|e| ApiError::Decode(e.to_string()))?;
        let method_parsed = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|e| ApiError::Decode(e.to_string()))?;
        let mut req = self.http.request(method_parsed, parsed.clone());
        let (origin, referer) = origin_pair(&self.base).map_err(ApiError::Decode)?;
        // 非 GET 写入必须带与服务器一致的 Origin / Referer，才能通过 sameOrigin。
        req = req.header("origin", &origin).header("referer", &referer);
        let cookie = self.jar.header_for(&parsed);
        if !cookie.is_empty() {
            req = req.header("cookie", cookie);
        }
        if !etag.is_empty() {
            req = req.header("if-none-match", etag);
        }
        if !last_modified.is_empty() {
            req = req.header("if-modified-since", last_modified);
        }
        if let Some(body) = body {
            req = req
                .header("content-type", "application/json; charset=utf-8")
                .body(body.to_vec());
        }
        let resp = req.send().map_err(|e| ApiError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let etag = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let last_modified = resp
            .headers()
            .get(reqwest::header::LAST_MODIFIED)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let final_url = resp.url().clone();
        let https = final_url.scheme() == "https";
        let host = final_url.host_str().unwrap_or("").to_string();
        let set_cookies: Vec<String> = resp
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok().map(|s| s.to_string()))
            .collect();
        for sc in set_cookies {
            self.jar.ingest(&sc, &host, https);
        }
        let bytes = resp.bytes().map_err(|e| ApiError::Network(e.to_string()))?.to_vec();
        let body = String::from_utf8_lossy(&bytes).into_owned();
        Ok(RawResp {
            status,
            body,
            bytes,
            content_type,
            etag,
            last_modified,
        })
    }

    pub fn get_json(&mut self, path: &str) -> Result<RawResp, ApiError> {
        let r = self.call("GET", path, None)?;
        if r.status == 401 || r.status == 403 {
            return Err(ApiError::Status {
                code: r.status,
                body: r.body,
            });
        }
        if r.status >= 400 {
            return Err(ApiError::Status {
                code: r.status,
                body: r.body,
            });
        }
        Ok(r)
    }
}

pub fn looks_like_image(bytes: &[u8], content_type: &str) -> bool {
    if content_type.starts_with("image/") {
        return true;
    }
    bytes.starts_with(&[0x89, b'P', b'N', b'G'])
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF8")
        || (bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
        || bytes.starts_with(b"<svg")
        || bytes.starts_with(b"<?xml")
}

#[cfg(test)]
pub(crate) mod mock {
    use super::*;
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;

    #[derive(Clone, Debug)]
    pub struct HttpReq {
        pub method: String,
        pub path: String,
        pub headers: HashMap<String, String>,
        pub body: String,
    }

    #[derive(Clone, Debug)]
    pub struct HttpResp {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
    }

    impl HttpResp {
        pub fn json(status: u16, body: &str) -> Self {
            Self {
                status,
                headers: vec![("content-type".into(), "application/json; charset=utf-8".into())],
                body: body.as_bytes().to_vec(),
            }
        }

        pub fn bytes(status: u16, content_type: &str, body: Vec<u8>) -> Self {
            Self {
                status,
                headers: vec![("content-type".into(), content_type.into())],
                body,
            }
        }
    }

    pub struct MockServer {
        pub url: String,
        stop: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            let _ = TcpStream::connect(self.url.trim_start_matches("http://"));
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    pub fn spawn<F>(handler: F) -> MockServer
    where
        F: Fn(&HttpReq) -> HttpResp + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.set_nonblocking(false).ok();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let handler = Arc::new(handler);
        let handle = std::thread::spawn(move || {
            while !stop2.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if stop2.load(Ordering::Relaxed) {
                            break;
                        }
                        let _ = handle_conn(stream, handler.as_ref());
                    }
                    Err(_) => break,
                }
            }
        });
        MockServer {
            url: format!("http://{addr}"),
            stop,
            handle: Some(handle),
        }
    }

    fn handle_conn<F>(mut stream: TcpStream, handler: &F) -> std::io::Result<()>
    where
        F: Fn(&HttpReq) -> HttpResp,
    {
        stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        loop {
            let n = stream.read(&mut tmp)?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = find_header_end(&buf) {
                let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
                let len = content_length(&head);
                if buf.len() >= pos + 4 + len {
                    break;
                }
            }
            if buf.len() > 2_000_000 {
                break;
            }
        }
        let Some(pos) = find_header_end(&buf) else {
            return Ok(());
        };
        let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
        let mut lines = head.split("\r\n");
        let start = lines.next().unwrap_or("");
        let mut sp = start.split_whitespace();
        let method = sp.next().unwrap_or("").to_string();
        let path = sp.next().unwrap_or("/").to_string();
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let body = String::from_utf8_lossy(&buf[pos + 4..]).into_owned();
        let req = HttpReq {
            method,
            path,
            headers,
            body,
        };
        let resp = handler(&req);
        let mut out = format!("HTTP/1.1 {} OK\r\n", resp.status);
        out.push_str(&format!("content-length: {}\r\n", resp.body.len()));
        out.push_str("connection: close\r\n");
        for (k, v) in resp.headers {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
        out.push_str("\r\n");
        stream.write_all(out.as_bytes())?;
        stream.write_all(&resp.body)?;
        Ok(())
    }

    fn find_header_end(buf: &[u8]) -> Option<usize> {
        buf.windows(4).position(|w| w == b"\r\n\r\n")
    }

    fn content_length(head: &str) -> usize {
        for line in head.split("\r\n") {
            if let Some((k, v)) = line.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    return v.trim().parse().unwrap_or(0);
                }
            }
        }
        0
    }

    /// 记录最近一次请求，并按 `_auth.js` 检查写请求的 Origin。
    pub fn recording_server() -> (MockServer, Arc<Mutex<Vec<HttpReq>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        let server = spawn(move |req| {
            log2.lock().unwrap().push(req.clone());
            let host = req.headers.get("host").cloned().unwrap_or_default();
            let origin = req.headers.get("origin").cloned();
            if !same_origin_allows(&req.method, origin.as_deref(), &host, None) {
                return HttpResp::json(403, r#"{"error":"forbidden"}"#);
            }
            if req.path.starts_with("/api/auth?op=login") {
                let mut resp = HttpResp::json(
                    200,
                    r#"{"ok":true,"user":{"username":"reader","role":"member","status":"active"},"exp":1}"#,
                );
                resp.headers.push((
                    "set-cookie".into(),
                    "__Host-df_at=access-token; Path=/; Secure; HttpOnly; SameSite=Lax".into(),
                ));
                resp.headers.push((
                    "set-cookie".into(),
                    "__Host-df_rt=refresh-token; Path=/; Secure; HttpOnly; SameSite=Lax".into(),
                ));
                return resp;
            }
            if req.path.starts_with("/api/auth?op=me") {
                let cookie = req.headers.get("cookie").cloned().unwrap_or_default();
                if cookie.contains("__Host-df_at=access-token") {
                    return HttpResp::json(
                        200,
                        r#"{"user":{"username":"reader","role":"member","status":"active"},"via":"session","exp":1,"authMode":"dual"}"#,
                    );
                }
                return HttpResp::json(401, r#"{"user":null,"via":null,"authMode":"dual"}"#);
            }
            HttpResp::json(404, r#"{"error":"not found"}"#)
        });
        (server, log)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::account_from_me;

    #[test]
    fn same_origin_matches_server_rules() {
        assert!(same_origin_allows("GET", Some("https://evil.example"), "kufeed.app", None));
        assert!(same_origin_allows("POST", None, "kufeed.app", None));
        assert!(same_origin_allows(
            "POST",
            Some("https://kufeed.app"),
            "kufeed.app",
            None
        ));
        assert!(same_origin_allows(
            "POST",
            Some("https://kufeed.app:443"),
            "kufeed.app",
            None
        ));
        assert!(!same_origin_allows(
            "POST",
            Some("https://evil.example"),
            "kufeed.app",
            None
        ));
        assert!(!same_origin_allows("POST", Some("not a url"), "kufeed.app", None));
        assert!(same_origin_allows(
            "POST",
            Some("https://kufeed.pages.dev"),
            "kufeed.app",
            Some("kufeed.pages.dev")
        ));
        assert!(!same_origin_allows(
            "POST",
            Some("https://kufeed.app"),
            "kufeed.app",
            Some("kufeed.pages.dev")
        ));
    }

    #[test]
    fn origin_pair_uses_server_origin() {
        let (origin, referer) = origin_pair("https://kufeed.app/").unwrap();
        assert_eq!(origin, "https://kufeed.app");
        assert_eq!(referer, "https://kufeed.app/");
        let (origin, _) = origin_pair("https://kufeed.pages.dev").unwrap();
        assert_eq!(origin, "https://kufeed.pages.dev");
    }

    #[test]
    fn host_cookie_roundtrip_and_secure_gate() {
        let mut jar = CookieJar::default();
        jar.ingest(
            "__Host-df_at=abc; Path=/; Secure; HttpOnly; SameSite=Lax",
            "kufeed.app",
            true,
        );
        let https = Url::parse("https://kufeed.app/api/auth?op=me").unwrap();
        assert_eq!(jar.header_for(&https), "__Host-df_at=abc");
        let other = Url::parse("https://kufeed.pages.dev/api/auth?op=me").unwrap();
        assert_eq!(jar.header_for(&other), "");
        let http = Url::parse("http://kufeed.app/api/auth?op=me").unwrap();
        assert_eq!(jar.header_for(&http), "");
    }

    #[test]
    fn login_sends_origin_and_replays_cookie() {
        let (server, log) = mock::recording_server();
        let mut client = Client::new(server.url.clone(), CookieJar::default()).unwrap();
        let body = br#"{"username":"reader","password":"secret","device":"test"}"#;
        let resp = client.call("POST", "/api/auth?op=login", Some(body)).unwrap();
        assert_eq!(resp.status, 200, "{}", resp.body);
        let me = client.call("GET", "/api/auth?op=me", None).unwrap();
        assert_eq!(me.status, 200, "{}", me.body);
        let account = account_from_me(&me.body).unwrap().unwrap();
        assert_eq!(account.username, "reader");
        let seen = log.lock().unwrap().clone();
        let login = seen.iter().find(|r| r.path.contains("op=login")).unwrap();
        let host = login.headers.get("host").cloned().unwrap();
        let origin = login.headers.get("origin").cloned().unwrap();
        assert!(same_origin_allows("POST", Some(&origin), &host, None), "{origin} vs {host}");
        assert!(login.headers.get("referer").unwrap().starts_with(&server.url));
        let me_req = seen.iter().find(|r| r.path.contains("op=me")).unwrap();
        let cookie = me_req.headers.get("cookie").cloned().unwrap_or_default();
        assert!(cookie.contains("__Host-df_at=access-token"), "{cookie}");
        assert!(cookie.contains("__Host-df_rt=refresh-token"), "{cookie}");
    }

    #[test]
    fn jar_persists_with_owner_only_mode() {
        let dir = std::env::temp_dir().join(format!("df-cookie-{}-{}", std::process::id(), now_ms()));
        let path = dir.join("session.cookies.json");
        let mut jar = CookieJar::default();
        jar.ingest("__Host-df_at=abc; Path=/; Secure", "kufeed.app", true);
        jar.save(&path).unwrap();
        let loaded = CookieJar::load(&path);
        assert_eq!(loaded.cookies.len(), 1);
        assert_eq!(loaded.cookies[0].value, "abc");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
