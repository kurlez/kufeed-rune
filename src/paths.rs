use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::collections::HashSet;
#[cfg(windows)]
use std::sync::{Mutex, OnceLock};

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
        if !claim_restrict(path) {
            return;
        }
        let user = std::env::var("USERNAME").unwrap_or_default();
        if user.is_empty() {
            return;
        }
        let _ = windows_command("icacls")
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
        let _ = windows_command("cmd")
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
