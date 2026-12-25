use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
#[cfg(windows)]
use std::collections::HashSet;

static CLI_CACHE_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

pub const DEFAULT_SERVER: &str = "https://kufeed.app";
pub const LEGACY_DEFAULT_SERVER: &str = "https://kfeed.vercel.app";
pub const MIRROR_SERVER: &str = "https://kufeed.pages.dev";
pub const DEFAULT_IMAGE_MAX: u64 = 500 * 1024 * 1024;
pub const DEFAULT_PRECACHE: u32 = 30;

#[cfg(windows)]
static RESTRICTED_FILES: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

pub fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn set_cli_cache_dir(path: Option<PathBuf>) {
    let slot = CLI_CACHE_DIR.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = path;
    }
}

pub fn cli_cache_dir() -> Option<PathBuf> {
    CLI_CACHE_DIR
        .get()
        .and_then(|slot| slot.lock().ok().and_then(|g| g.clone()))
}

pub fn default_home() -> PathBuf {
    default_home_inner()
}

pub fn bootstrap_path() -> PathBuf {
    default_home().join("bootstrap.json")
}

pub fn read_bootstrap_cache_dir() -> Option<PathBuf> {
    read_bootstrap_cache_dir_at(&bootstrap_path())
}

pub fn read_bootstrap_cache_dir_at(path: &Path) -> Option<PathBuf> {
    let raw = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let dir = v.get("cache_dir")?.as_str()?.trim();
    if dir.is_empty() {
        None
    } else {
        Some(PathBuf::from(dir))
    }
}

pub fn write_bootstrap_cache_dir(dir: Option<&Path>) -> Result<(), String> {
    write_bootstrap_cache_dir_at(&bootstrap_path(), dir)
}

pub fn write_bootstrap_cache_dir_at(path: &Path, dir: Option<&Path>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let body = match dir {
        Some(dir) => serde_json::json!({ "cache_dir": dir.to_string_lossy() }).to_string(),
        None => serde_json::json!({ "cache_dir": "" }).to_string(),
    };
    write_private(path, body.as_bytes())?;
    Ok(())
}

pub struct CacheDirChoice {
    pub cli: Option<PathBuf>,
    pub env_cache: Option<PathBuf>,
    pub env_home: Option<PathBuf>,
    pub bootstrap: Option<PathBuf>,
    pub default: PathBuf,
}

pub fn resolve_cache_dir(choice: &CacheDirChoice) -> PathBuf {
    for candidate in [
        choice.cli.as_ref(),
        choice.env_cache.as_ref(),
        choice.env_home.as_ref(),
        choice.bootstrap.as_ref(),
    ] {
        if let Some(path) = candidate {
            if !path.as_os_str().is_empty() {
                return path.clone();
            }
        }
    }
    choice.default.clone()
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var(name).ok().and_then(|p| {
        let t = p.trim();
        if t.is_empty() {
            None
        } else {
            Some(PathBuf::from(t))
        }
    })
}

pub fn cache_dir_overridden() -> bool {
    cli_cache_dir().is_some() || env_path("DAILY_FEED_CACHE_DIR").is_some() || env_path("DAILY_FEED_HOME").is_some()
}

pub fn app_home() -> PathBuf {
    resolve_cache_dir(&CacheDirChoice {
        cli: cli_cache_dir(),
        env_cache: env_path("DAILY_FEED_CACHE_DIR"),
        env_home: env_path("DAILY_FEED_HOME"),
        bootstrap: read_bootstrap_cache_dir(),
        default: default_home(),
    })
}

pub fn prepare_cache_dir(path: &Path) -> Result<PathBuf, String> {
    let trimmed = path.to_string_lossy();
    if trimmed.trim().is_empty() {
        return Err("缓存目录不能为空".into());
    }
    std::fs::create_dir_all(path).map_err(|e| format!("无法创建缓存目录：{e}"))?;
    if !path.is_dir() {
        return Err("缓存路径不是目录".into());
    }
    let probe = path.join(".daily-feed-write-test");
    std::fs::write(&probe, b"ok").map_err(|e| format!("缓存目录不可写：{e}"))?;
    let _ = std::fs::remove_file(&probe);
    restrict_dir(path);
    Ok(path.to_path_buf())
}

/// Replace a file in one step. A crash or a concurrent reader sees either the
/// old contents or the new ones, never a truncated file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().ok_or("文件路径无效")?.to_string_lossy();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_file_name(format!(".{name}.{}-{seq}.tmp", std::process::id()));
    let written = std::fs::write(&temp, bytes);
    let _guard = FILES.write().unwrap_or_else(|p| p.into_inner());
    written
        .and_then(|()| {
            // Unix permissions follow the renamed file, so set them first.
            #[cfg(unix)]
            restrict_file(&temp);
            replace_file(&temp, path)
        })
        .or_else(|_| {
            // Windows can refuse to replace a file that another program holds
            // open or that lacks delete permission. It may still be writable.
            let _ = std::fs::remove_file(&temp);
            std::fs::write(path, bytes)
        })
        .map_err(|e| e.to_string())
}

// Windows refuses to replace a file while someone reads it. The app's own
// readers and writers of replaceable files take turns through this lock.
static FILES: std::sync::RwLock<()> = std::sync::RwLock::new(());

/// Read a file that `write_atomic` may replace at any time.
pub fn read_whole(path: &Path) -> std::io::Result<Vec<u8>> {
    let _guard = FILES.read().unwrap_or_else(|p| p.into_inner());
    std::fs::read(path)
}

// Another program, such as a virus scanner, can also hold the file briefly.
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = if cfg!(windows) { 20 } else { 0 };
    loop {
        match std::fs::rename(from, to) {
            Err(err) if tries > 0 && err.kind() == std::io::ErrorKind::PermissionDenied => {
                tries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            result => return result,
        }
    }
}

/// Like `write_atomic`, for a file that only this user may read.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_atomic(path, bytes)?;
    // The replacement starts with the directory's permissions on Windows.
    #[cfg(windows)]
    restrict_acl(path);
    Ok(())
}

pub fn copy_cache_if_empty(from: &Path, to: &Path) -> Result<bool, String> {
    if from == to {
        return Ok(false);
    }
    if to.join("feed.sqlite").exists() {
        return Ok(false);
    }
    if !from.join("feed.sqlite").exists() && !from.join("session.cookies.json").exists() {
        return Ok(false);
    }
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    let cookies = from.join("session.cookies.json");
    if cookies.exists() {
        std::fs::copy(&cookies, to.join("session.cookies.json")).map_err(|e| e.to_string())?;
    }
    for name in ["images", "reader-cache"] {
        let src = from.join(name);
        if src.is_dir() {
            copy_dir(&src, &to.join(name))?;
        }
    }
    // Last, because its presence marks the target as a complete library.
    if from.join("feed.sqlite").exists() {
        crate::store::copy_database(from, to)?;
    }
    Ok(true)
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(from).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let dest = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else {
            std::fs::copy(entry.path(), dest).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(target_os = "macos")]
fn default_home_inner() -> PathBuf {
    home_dir().join("Library/Application Support/每日推荐")
}

#[cfg(target_os = "windows")]
fn default_home_inner() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(home_dir)
        .join("每日推荐")
}

#[cfg(all(unix, not(target_os = "macos")))]
fn default_home_inner() -> PathBuf {
    if let Ok(p) = std::env::var("XDG_DATA_HOME") {
        if !p.trim().is_empty() {
            return PathBuf::from(p).join("daily-feed");
        }
    }
    home_dir().join(".local/share/daily-feed")
}

pub fn headless_capture() -> bool {
    std::env::args().any(|a| {
        matches!(
            a.as_str(),
            "--snap" | "--scene" | "--tree" | "--script" | "--html" | "--trace" | "--strip" | "--video"
        ) || a.starts_with("--snap=")
            || a.starts_with("--scene=")
            || a.starts_with("--size=")
    })
}

pub fn restrict_dir(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

pub fn restrict_file(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(windows)]
    {
        if claim_restrict(path) {
            restrict_acl(path);
        }
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = path;
    }
}

#[cfg(windows)]
fn restrict_acl(path: &Path) {
    let user = std::env::var("USERNAME").unwrap_or_default();
    if user.is_empty() {
        return;
    }
    // Delete permission lets a later save replace the file.
    let _ = windows_command("icacls")
        .arg(path)
        .arg("/inheritance:r")
        .arg("/grant:r")
        .arg(format!("{user}:(R,W,D)"))
        .status();
}

#[cfg(windows)]
fn claim_restrict(path: &Path) -> bool {
    let set = RESTRICTED_FILES.get_or_init(|| Mutex::new(HashSet::new()));
    match set.lock() {
        Ok(mut guard) => guard.insert(path.to_path_buf()),
        Err(_) => true,
    }
}

#[cfg(windows)]
fn windows_command(program: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

pub fn copy_to_clipboard(text: &str) -> bool {
    if text.is_empty() || headless_capture() {
        return !text.is_empty();
    }
    #[cfg(target_os = "macos")]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};
        if let Ok(mut child) = Command::new("pbcopy").stdin(Stdio::piped()).spawn() {
            if let Some(stdin) = child.stdin.as_mut() {
                let _ = stdin.write_all(text.as_bytes());
            }
            return child.wait().map(|s| s.success()).unwrap_or(false);
        }
        false
    }
    #[cfg(target_os = "windows")]
    {
        use std::io::Write;
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(mut child) = Command::new("cmd")
            .args(["/C", "clip"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(stdin) = child.stdin.as_mut() {
                let _ = stdin.write_all(text.as_bytes());
            }
            return child.wait().map(|s| s.success()).unwrap_or(false);
        }
        false
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};
        for (bin, args) in [
            ("wl-copy", Vec::<&str>::new()),
            ("xclip", vec!["-selection", "clipboard"]),
            ("xsel", vec!["--clipboard", "--input"]),
        ] {
            if let Ok(mut child) = Command::new(bin).args(&args).stdin(Stdio::piped()).spawn() {
                if let Some(stdin) = child.stdin.as_mut() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                if child.wait().map(|s| s.success()).unwrap_or(false) {
                    return true;
                }
            }
        }
        false
    }
}

pub fn external_domain(url: &str) -> String {
    let trimmed = url.trim();
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return String::new();
    };
    let Some(host) = parsed.host_str() else {
        return String::new();
    };
    match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    }
}

/// Percent-encode quotes, spaces and control characters so a feed URL is one
/// inert argument to the platform's opener.
fn browser_url(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    (matches!(parsed.scheme(), "https" | "http") && parsed.has_host()).then(|| parsed.to_string())
}

pub fn open_external(url: &str) {
    let Some(url) = browser_url(url) else {
        return;
    };
    if cfg!(test) || headless_capture() || std::env::var("DAILY_FEED_NO_OPEN").ok().as_deref() == Some("1") {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(&url).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        // `cmd /C start` treats an unquoted `&` as a command separator, which
        // truncates query strings and would run whatever follows it.
        let _ = windows_command("rundll32.exe").args(["url.dll,FileProtocolHandler", &url]).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
    }
}

pub fn fnv_key(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

pub fn migrate_legacy_default_server(url: &str) -> Option<String> {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed == LEGACY_DEFAULT_SERVER {
        Some(DEFAULT_SERVER.to_string())
    } else {
        None
    }
}

pub fn absolute_url(base: &str, path: &str) -> String {
    let path = path.trim();
    if path.starts_with("https://") || path.starts_with("http://") {
        return path.to_string();
    }
    let base = base.trim_end_matches('/');
    if path.starts_with('/') {
        format!("{base}{path}")
    } else {
        format!("{base}/{path}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_urls_keep_every_query_parameter_and_stay_one_argument() {
        assert_eq!(
            browser_url("https://example.test/watch?v=a&t=12&list=b#part").as_deref(),
            Some("https://example.test/watch?v=a&t=12&list=b#part")
        );
        let odd = browser_url("https://example.test/a b?q=\"x\" & calc#\"y z").unwrap();
        assert!(!odd.contains([' ', '"', '\t', '\n']), "{odd}");
        for bad in ["", "calc.exe", "file:///C:/Windows/System32/calc.exe", "javascript:alert(1)", "https://"] {
            assert!(browser_url(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn default_server_is_kufeed_app() {
        assert_eq!(DEFAULT_SERVER, "https://kufeed.app");
        assert_eq!(MIRROR_SERVER, "https://kufeed.pages.dev");
    }

    #[test]
    fn migrates_legacy_default_with_or_without_slash() {
        assert_eq!(
            migrate_legacy_default_server("https://kfeed.vercel.app").as_deref(),
            Some(DEFAULT_SERVER)
        );
        assert_eq!(
            migrate_legacy_default_server("https://kfeed.vercel.app/").as_deref(),
            Some(DEFAULT_SERVER)
        );
        assert_eq!(
            migrate_legacy_default_server("  https://kfeed.vercel.app/  ").as_deref(),
            Some(DEFAULT_SERVER)
        );
    }

    #[test]
    fn external_domain_extracts_host_and_port() {
        assert_eq!(external_domain("https://www.example.com/a?b=1"), "www.example.com");
        assert_eq!(external_domain("http://kufeed.app:8080/read"), "kufeed.app:8080");
        assert_eq!(external_domain("https://例子.测试/路径"), "xn--fsqu00a.xn--0zwm56d");
        assert_eq!(external_domain("not a url"), "");
        assert_eq!(external_domain("ftp://example.com/file"), "example.com");
    }

    #[test]
    fn cache_dir_precedence_is_cli_then_env_then_bootstrap() {
        let choice = CacheDirChoice {
            cli: Some(PathBuf::from("/cli")),
            env_cache: Some(PathBuf::from("/env-cache")),
            env_home: Some(PathBuf::from("/env-home")),
            bootstrap: Some(PathBuf::from("/boot")),
            default: PathBuf::from("/default"),
        };
        assert_eq!(resolve_cache_dir(&choice), PathBuf::from("/cli"));
        let choice = CacheDirChoice { cli: None, ..choice };
        assert_eq!(resolve_cache_dir(&choice), PathBuf::from("/env-cache"));
        let choice = CacheDirChoice { env_cache: None, ..choice };
        assert_eq!(resolve_cache_dir(&choice), PathBuf::from("/env-home"));
        let choice = CacheDirChoice { env_home: None, ..choice };
        assert_eq!(resolve_cache_dir(&choice), PathBuf::from("/boot"));
        let choice = CacheDirChoice { bootstrap: None, ..choice };
        assert_eq!(resolve_cache_dir(&choice), PathBuf::from("/default"));
    }

    #[test]
    fn bootstrap_roundtrip_and_empty_target_copy() {
        let root = std::env::temp_dir().join(format!("df-boot-{}", now_ms()));
        let _ = std::fs::remove_dir_all(&root);
        let boot = root.join("bootstrap.json");
        let custom = root.join("custom");
        write_bootstrap_cache_dir_at(&boot, Some(&custom)).unwrap();
        assert_eq!(read_bootstrap_cache_dir_at(&boot).as_deref(), Some(custom.as_path()));
        let from = root.join("from");
        std::fs::create_dir_all(from.join("images")).unwrap();
        // Keep a connection open, so the latest edit is still in the WAL file.
        let live = crate::store::Db::open(&from).unwrap();
        live.set_read("article1", true, 10, "manual").unwrap();
        std::fs::write(from.join("session.cookies.json"), b"{}").unwrap();
        std::fs::write(from.join("images").join("a"), b"img").unwrap();
        let to = root.join("to");
        assert!(copy_cache_if_empty(&from, &to).unwrap());
        assert!(crate::store::Db::open(&to).unwrap().has_pending().unwrap());
        assert_eq!(std::fs::read(to.join("images").join("a")).unwrap(), b"img");
        assert!(!copy_cache_if_empty(&from, &to).unwrap());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn replacing_a_file_leaves_whole_contents_for_concurrent_readers() {
        let root = std::env::temp_dir().join(format!("df-atomic-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("session.json");
        let body = |n: u8| vec![b'a' + n; 200_000];
        write_atomic(&path, &body(0)).unwrap();
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| (0..60).for_each(|n| write_atomic(&path, &body(n % 20)).unwrap()));
            while !writer.is_finished() {
                let Ok(bytes) = read_whole(&path) else { continue };
                assert!(bytes.len() == 200_000 && bytes.iter().all(|b| *b == bytes[0]));
            }
        });
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1, "temporary files are cleaned up");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn leaves_custom_and_current_servers_untouched() {
        assert_eq!(migrate_legacy_default_server(DEFAULT_SERVER), None);
        assert_eq!(migrate_legacy_default_server(MIRROR_SERVER), None);
        assert_eq!(
            migrate_legacy_default_server("https://example.test"),
            None
        );
        assert_eq!(
            migrate_legacy_default_server("https://kfeed.vercel.app/custom"),
            None
        );
    }
}
