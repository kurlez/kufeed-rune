//! Keep the existing library in place for its owner. A different account or
//! custom server gets a separate database, cookie jar, outbox and media cache.
use super::*;
use std::path::Path;

pub(super) fn open_current(root: &Path) -> Result<Db, crate::store::StoreError> {
    let db = Db::open(root)?;
    if let Some(key) = db.meta("active_profile")? {
        if key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Db::open(&root.join("profiles").join(key));
        }
    }
    Ok(db)
}

fn service(server: &str) -> &str {
    let server = server.trim_end_matches('/');
    if server == MIRROR_SERVER {
        DEFAULT_SERVER
    } else {
        server
    }
}

pub(super) fn activate(
    root: &Path,
    user: &str,
    server: &str,
    jar: &CookieJar,
) -> Result<PathBuf, String> {
    let root_db = Db::open(root).map_err(|e| e.to_string())?;
    let previous = root_db
        .meta("username")
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let base = root_db
        .meta("server")
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| DEFAULT_SERVER.into());
    let key = if previous.is_empty() || (previous == user && service(&base) == service(server)) {
        String::new()
    } else {
        let scope = serde_json::to_vec(&(service(server), user)).map_err(|e| e.to_string())?;
        sync::body_hash(&scope)
    };
    let home = if key.is_empty() {
        root.to_owned()
    } else {
        root.join("profiles").join(&key)
    };
    let db = Db::open(&home).map_err(|e| e.to_string())?;
    db.set_meta("username", user).map_err(|e| e.to_string())?;
    db.set_meta("server", server).map_err(|e| e.to_string())?;
    db.set_meta("login_server", "").map_err(|e| e.to_string())?;
    jar.save(&cookie_path(&home))?;
    root_db
        .set_meta("active_profile", &key)
        .map_err(|e| e.to_string())?;
    Ok(home)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_accounts_never_replays_another_users_pending_edits() {
        let root =
            std::env::temp_dir().join(format!("df-profiles-{}-{}", std::process::id(), now_ms()));
        let jar = CookieJar::default();
        let first = activate(&root, "alice", DEFAULT_SERVER, &jar).unwrap();
        assert_eq!(first, root);
        let db = Db::open(&first).unwrap();
        db.set_read("ab32ee925d", true, 500, "manual").unwrap();
        db.put_document("ab32ee925d", "sum", "私人内容").unwrap();
        let second = activate(&root, "bob", DEFAULT_SERVER, &jar).unwrap();
        assert_ne!(second, first);
        assert_eq!(open_current(&root).unwrap().home, second);
        let other = Db::open(&second).unwrap();
        assert!(!other.has_pending().unwrap());
        assert!(other.load_documents_for("ab32ee925d").unwrap().is_empty());
        let third = activate(&root, "alice", "https://example.test", &jar).unwrap();
        assert_ne!(third, first);
        assert_ne!(third, second);
        let original = activate(&root, "alice", MIRROR_SERVER, &jar).unwrap();
        assert_eq!(open_current(&root).unwrap().home, original);
        assert_eq!(original, first);
        assert!(db.has_pending().unwrap());
        drop(other);
        drop(db);
        let _ = std::fs::remove_dir_all(root);
    }
}
