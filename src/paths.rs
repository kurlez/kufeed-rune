use std::path::{Path, PathBuf};

pub const DEFAULT_SERVER: &str = "https://kfeed.vercel.app";
pub const MIRROR_SERVER: &str = "https://kufeed.pages.dev";
pub const DEFAULT_IMAGE_MAX: u64 = 500 * 1024 * 1024;
pub const DEFAULT_PRECACHE: u32 = 30;

pub fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn app_home() -> PathBuf {
    if let Ok(p) = std::env::var("DAILY_FEED_HOME") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    default_home()
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(target_os = "macos")]
fn default_home() -> PathBuf {
    home_dir().join("Library/Application Support/每日推荐")
}

#[cfg(target_os = "windows")]
fn default_home() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(home_dir)
        .join("每日推荐")
}

#[cfg(all(unix, not(target_os = "macos")))]
fn default_home() -> PathBuf {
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
        let user = std::env::var("USERNAME").unwrap_or_default();
        if user.is_empty() {
            return;
        }
        let _ = std::process::Command::new("icacls")
            .arg(path)
            .arg("/inheritance:r")
            .arg("/grant:r")
            .arg(format!("{user}:(R,W)"))
            .status();
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = path;
    }
}

pub fn open_external(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    if headless_capture() || std::env::var("DAILY_FEED_NO_OPEN").ok().as_deref() == Some("1") {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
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
