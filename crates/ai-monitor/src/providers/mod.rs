mod agy;
mod grok;
mod parse;

use crate::{
    config::Config,
    http::Http,
    model::{Card, FetchError, Source},
};
use serde_json::Value;
use std::{
    env,
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, LazyLock, atomic::AtomicBool},
    time::Duration,
};

// Deliberately no Debug: this object contains authentication material.
pub struct Prepared {
    pub identity: String,
    token: String,
    account: Option<String>,
    profile: Option<PathBuf>,
}

pub fn prepare(source: Source, config: &Config) -> Result<Prepared, FetchError> {
    let mut input = Prepared {
        identity: String::new(),
        token: String::new(),
        account: None,
        profile: None,
    };
    match source {
        Source::Codex => {
            let auth = read_json(&config.codex.join("auth.json"))?;
            input.token = auth
                .pointer("/tokens/access_token")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .into();
            input.account = auth
                .pointer("/tokens/account_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if input.token.is_empty() {
                return Err(FetchError::auth("请先登录 Codex 订阅账户"));
            }
        }
        Source::Agy | Source::Agy2 => {
            let profile = if source == Source::Agy {
                &config.agy
            } else {
                &config.agy2
            };
            input.identity = agy::profile_identity(profile, source.title())?;
            input.profile = Some(profile.clone());
            return Ok(input);
        }
        Source::Go => {
            input.token = opencode_go_key(&config.omp, &config.opencode)?;
            if input.token.is_empty() {
                return Err(FetchError::auth("请先连接 OpenCode Go"));
            }
        }
        Source::Grok => {
            let credential = grok_credential(&config.omp, chrono::Utc::now().timestamp())?;
            input.token = credential.access;
            input.account = credential.account;
        }
        Source::OpenRouter => {
            if config.openrouter_key.exists() {
                input.token = read_text(&config.openrouter_key)?.trim().into();
            } else if let Some(key) = env::var("OPENROUTER_MANAGEMENT_KEY")
                .ok()
                .or_else(|| env::var("OPENROUTER_API_KEY").ok())
            {
                input.token = key.trim().into();
            } else if let Some(key) = omp_auth_key(&config.omp, "openrouter") {
                input.token = key;
            } else {
                input.token = opencode_key(&config.opencode, "openrouter")?;
            }
            if input.token.is_empty() {
                return Err(FetchError::auth("未配置余额查询凭据"));
            }
        }
    }
    // Account ID when available, credential fingerprint otherwise.
    input.identity = fingerprint(input.account.as_deref().unwrap_or(&input.token));
    Ok(input)
}

#[derive(Default)]
pub struct Session {
    pub(crate) stop: Arc<AtomicBool>,
}

pub fn fetch(
    source: Source,
    input: &Prepared,
    http: &Http,
    config: &Config,
    session: &mut Session,
) -> Result<Vec<Card>, FetchError> {
    match source {
        Source::Codex => parse::codex(&http.get(
            "https://chatgpt.com/backend-api/wham/usage",
            &input.token,
            input.account.as_deref(),
        )?),
        Source::Agy | Source::Agy2 => agy::fetch(
            input.profile.as_deref().ok_or_else(FetchError::format)?,
            source.title(),
            &config.home,
            &session.stop,
        ),
        Source::Go => parse::go(
            &http.get("https://opencode.ai/zen/go/v1/usage", &input.token, None)?,
            source.title(),
        ),
        Source::OpenRouter => parse::openrouter(&http.get(
            "https://openrouter.ai/api/v1/credits",
            &input.token,
            None,
        )?),
        Source::Grok => {
            let (weekly, monthly) = http.grok(&input.token)?;
            grok::parse(&weekly, monthly.as_ref(), chrono::Utc::now().timestamp())
        }
    }
}

fn opencode_key(root: &Path, provider: &str) -> Result<String, FetchError> {
    if let Ok(auth) = read_json(&root.join("auth.json"))
        && let Some(key) = auth
            .get(provider)
            .and_then(|v| v.get("key"))
            .and_then(Value::as_str)
    {
        return Ok(key.into());
    }
    let accounts = read_json(&root.join("account.json"))?;
    let active = accounts
        .get("active")
        .and_then(|v| v.get(provider))
        .and_then(Value::as_str)
        .ok_or_else(|| FetchError::auth("未配置余额查询凭据"))?;
    let account = accounts
        .get("accounts")
        .and_then(|v| v.get(active))
        .ok_or_else(FetchError::format)?;
    account
        .pointer("/credential/key")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| FetchError::auth("未配置余额查询凭据"))
}
/// An omp OAuth credential as stored, decoded once and never logged.
struct Oauth {
    access: String,
    account: Option<String>,
    /// Unix seconds; `None` when omp recorded no expiry.
    expires: Option<i64>,
}

fn grok_credential(omp_root: &Path, now: i64) -> Result<Oauth, FetchError> {
    let mut saw_expired = false;
    // Each DB is ordered newest first. Skip expired rows within each profile
    // before comparing its best candidate with the other profiles.
    let mut usable = |data: &Value| {
        let credential = oauth(data)?;
        if credential.expires.is_some_and(|expiry| expiry <= now) {
            saw_expired = true;
            return None;
        }
        Some(credential)
    };
    omp_databases(omp_root)
        .filter_map(|path| omp_credential_in_db(&path, "xai-oauth", &vault_master_key, &mut usable))
        .max_by_key(|(updated, _)| *updated)
        .map(|(_, credential)| credential)
        .ok_or_else(|| {
            // Only omp refreshes its credentials.
            if saw_expired {
                FetchError::auth("登录已过期 · 请在 omp 重新登录 Grok")
            } else {
                FetchError::auth("请先在 omp 登录 SuperGrok")
            }
        })
}

fn api_key(data: &Value) -> Option<String> {
    data.get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
}

fn oauth(data: &Value) -> Option<Oauth> {
    let access = data
        .get("access")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())?;
    Some(Oauth {
        access: access.to_owned(),
        account: data
            .get("accountId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
        // omp stores milliseconds since the epoch.
        expires: data
            .get("expires")
            .and_then(Value::as_i64)
            .map(|ms| ms.div_euclid(1000)),
    })
}

fn omp_databases(omp_root: &Path) -> impl Iterator<Item = PathBuf> {
    let mut paths = vec![omp_root.join("agent/agent.db"), omp_root.join("agent.db")];
    if let Ok(entries) = fs::read_dir(omp_root.join("profiles")) {
        let mut profiles: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("agent/agent.db"))
            .filter(|path| path.is_file())
            .collect();
        profiles.sort();
        paths.extend(profiles);
    }
    paths.into_iter().filter(|path| path.is_file())
}

fn omp_credential_in_db<T>(
    path: &Path,
    provider: &str,
    master_key: &dyn Fn() -> Option<Vec<u8>>,
    mut extract: impl FnMut(&Value) -> Option<T>,
) -> Option<(i64, T)> {
    let connection = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    // Current omp seals credentials: `data` is ciphertext and `salt` is set.
    // Older databases have no salt column and store plaintext JSON.
    let has_salt = connection
        .prepare("PRAGMA table_info(auth_credentials)")
        .ok()?
        .query_map([], |row| row.get::<_, String>(1))
        .ok()?
        .any(|name| name.as_deref() == Ok("salt"));
    let sql = if has_salt {
        "SELECT data, salt, updated_at FROM auth_credentials WHERE provider = ?1 AND disabled_cause IS NULL ORDER BY updated_at DESC, id DESC"
    } else {
        "SELECT data, NULL, updated_at FROM auth_credentials WHERE provider = ?1 AND disabled_cause IS NULL ORDER BY updated_at DESC, id DESC"
    };
    let mut stmt = connection.prepare(sql).ok()?;
    let mut rows = stmt.query([provider]).ok()?;
    let mut master: Option<Vec<u8>> = None;
    let mut master_resolved = false;
    while let Ok(Some(row)) = rows.next() {
        let Ok(text) = row.get::<_, String>(0) else {
            continue;
        };
        let salt: Option<String> = row.get(1).ok().flatten();
        let text = match salt {
            None => text,
            Some(salt) => {
                if !master_resolved {
                    master_resolved = true;
                    master = master_key();
                }
                let Some(master) = master.as_deref() else {
                    continue;
                };
                let Some(text) = unseal_credential(master, &text, &salt) else {
                    continue;
                };
                text
            }
        };
        if let Ok(data) = serde_json::from_str::<Value>(&text)
            && let Some(found) = extract(&data)
        {
            return Some((row.get(2).unwrap_or(i64::MIN), found));
        }
    }
    None
}

/// omp's credential seal: HKDF-SHA256(master, salt, "omp credential v1", 44)
/// splits into an AES-256-GCM key and nonce; `data` is base64(ciphertext||tag).
fn unseal_credential(master: &[u8], data: &str, salt: &str) -> Option<String> {
    use aes_gcm::{Aes256Gcm, KeyInit, aead::Aead};
    use base64::{Engine, engine::general_purpose::STANDARD};
    use hkdf::Hkdf;
    use sha2::Sha256;

    if master.len() != 32 {
        return None;
    }
    let raw = STANDARD.decode(data.trim()).ok()?;
    if raw.len() < 16 {
        return None;
    }
    let salt = STANDARD.decode(salt.trim()).ok()?;
    let mut derived = [0u8; 44];
    Hkdf::<Sha256>::new(Some(&salt), master)
        .expand(b"omp credential v1", &mut derived)
        .ok()?;
    let cipher = Aes256Gcm::new((&derived[..32]).into());
    let plain = cipher.decrypt((&derived[32..]).into(), raw.as_ref()).ok()?;
    String::from_utf8(plain).ok()
}

/// The omp vault master key lives in the OS Secret Service (Bun.secrets:
/// service `sh.omp.agent`, account `credential-key`). Read it once per
/// process through `secret-tool`; never persisted or printed.
fn vault_master_key() -> Option<Vec<u8>> {
    static CACHE: LazyLock<Option<Vec<u8>>> = LazyLock::new(|| {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let stop = AtomicBool::new(false);
        let mut command = Command::new("secret-tool");
        command.args([
            "lookup",
            "service",
            "sh.omp.agent",
            "account",
            "credential-key",
        ]);
        let (status, out) =
            crate::subprocess::output(command, &stop, Duration::from_secs(5)).ok()?;
        if !status.success() {
            return None;
        }
        let raw = STANDARD.decode(out.trim()).ok()?;
        (raw.len() == 32).then_some(raw)
    });
    CACHE.clone()
}

pub fn omp_auth_key(omp_root: &Path, provider: &str) -> Option<String> {
    // API keys retain the default database's precedence over profiles.
    omp_databases(omp_root)
        .find_map(|path| omp_credential_in_db(&path, provider, &vault_master_key, api_key))
        .map(|(_, key)| key)
}

fn opencode_go_key(omp_root: &Path, opencode_root: &Path) -> Result<String, FetchError> {
    if let Some(key) =
        omp_auth_key(omp_root, "opencode-go").or_else(|| omp_auth_key(omp_root, "opencode-zen"))
    {
        return Ok(key);
    }
    let auth_path = opencode_root.join("auth.json");
    if auth_path.exists() {
        let auth = read_json(&auth_path)?;
        if let Some(key) = auth
            .pointer("/opencode-go/key")
            .and_then(Value::as_str)
            .filter(|k| !k.trim().is_empty())
        {
            return Ok(key.trim().to_string());
        }
    }
    Err(FetchError::auth("请先连接 OpenCode Go"))
}

pub fn read_json(path: &Path) -> Result<Value, FetchError> {
    serde_json::from_str(&read_text(path)?).map_err(|_| FetchError::auth("登录文件格式无法识别"))
}

fn read_text(path: &Path) -> Result<String, FetchError> {
    let mut text = String::new();
    File::open(path)
        .and_then(|file| file.take(1024 * 1024 + 1).read_to_string(&mut text))
        .map_err(|_| FetchError::auth("无法读取登录凭据"))?;
    if text.len() > 1024 * 1024 {
        return Err(FetchError::auth("登录文件过大"));
    }
    Ok(text)
}

pub fn fingerprint(value: &str) -> String {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tempfile::tempdir;

    fn create_agent_db(db_path: &Path, records: &[(i64, &str, &str, Option<&str>, i64)]) {
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let conn = Connection::open(db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE auth_credentials (
                id INTEGER PRIMARY KEY,
                provider TEXT,
                credential_type TEXT,
                data TEXT,
                disabled_cause TEXT,
                created_at INTEGER,
                updated_at INTEGER
            );",
        )
        .unwrap();
        for (id, provider, key, disabled, updated_at) in records {
            let data = serde_json::json!({ "key": key }).to_string();
            conn.execute(
                "INSERT INTO auth_credentials (id, provider, credential_type, data, disabled_cause, created_at, updated_at) VALUES (?1, ?2, 'api_key', ?3, ?4, ?5, ?5)",
                rusqlite::params![id, provider, data, disabled, updated_at],
            )
            .unwrap();
        }
    }

    #[test]
    fn omp_auth_key_prefers_active_latest_key() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("agent/agent.db");
        create_agent_db(
            &db_path,
            &[
                (1, "opencode-go", "old_key", None, 100),
                (
                    2,
                    "opencode-go",
                    "disabled_key",
                    Some("deleted by user"),
                    300,
                ),
                (3, "opencode-go", "latest_key", None, 200),
            ],
        );
        let key = omp_auth_key(dir.path(), "opencode-go");
        assert_eq!(key.as_deref(), Some("latest_key"));
    }

    #[test]
    fn omp_auth_key_finds_profile_key_when_agent_missing() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("profiles/p1/agent/agent.db");
        create_agent_db(&db_path, &[(1, "opencode-go", "profile_key", None, 100)]);
        let key = omp_auth_key(dir.path(), "opencode-go");
        assert_eq!(key.as_deref(), Some("profile_key"));
    }

    #[test]
    fn opencode_go_key_prefers_omp_over_auth_json() {
        let omp_dir = tempdir().unwrap();
        let opencode_dir = tempdir().unwrap();
        create_agent_db(
            &omp_dir.path().join("agent/agent.db"),
            &[(1, "opencode-go", "omp_fresh_key", None, 200)],
        );
        fs::write(
            opencode_dir.path().join("auth.json"),
            r#"{"opencode-go":{"key":"expired_auth_key"}}"#,
        )
        .unwrap();

        let key = opencode_go_key(omp_dir.path(), opencode_dir.path()).unwrap();
        assert_eq!(key, "omp_fresh_key");
    }

    #[test]
    fn opencode_go_key_falls_back_to_auth_json() {
        let omp_dir = tempdir().unwrap();
        let opencode_dir = tempdir().unwrap();
        fs::write(
            opencode_dir.path().join("auth.json"),
            r#"{"opencode-go":{"key":"auth_json_key"}}"#,
        )
        .unwrap();

        let key = opencode_go_key(omp_dir.path(), opencode_dir.path()).unwrap();
        assert_eq!(key, "auth_json_key");
    }

    /// One `auth_credentials` row; `data` is stored as given, sealed or not.
    struct Row<'a> {
        id: i64,
        provider: &'a str,
        data: &'a str,
        salt: Option<String>,
        disabled: Option<&'a str>,
        updated_at: i64,
    }

    fn create_salted_agent_db(db_path: &Path, records: &[Row<'_>]) {
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let conn = Connection::open(db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE auth_credentials (
                id INTEGER PRIMARY KEY,
                provider TEXT,
                credential_type TEXT,
                data TEXT,
                salt TEXT,
                disabled_cause TEXT,
                created_at INTEGER,
                updated_at INTEGER
            );",
        )
        .unwrap();
        for row in records {
            conn.execute(
                "INSERT INTO auth_credentials (id, provider, credential_type, data, salt, disabled_cause, created_at, updated_at) VALUES (?1, ?2, 'oauth', ?3, ?4, ?5, ?6, ?6)",
                rusqlite::params![row.id, row.provider, row.data, row.salt, row.disabled, row.updated_at],
            )
            .unwrap();
        }
    }

    fn seal(master: &[u8], salt: &[u8], plain: &str) -> String {
        use aes_gcm::{Aes256Gcm, KeyInit, aead::Aead};
        use base64::{Engine, engine::general_purpose::STANDARD};
        use hkdf::Hkdf;
        use sha2::Sha256;
        let mut derived = [0u8; 44];
        Hkdf::<Sha256>::new(Some(salt), master)
            .expand(b"omp credential v1", &mut derived)
            .unwrap();
        let cipher = Aes256Gcm::new((&derived[..32]).into());
        let sealed = cipher
            .encrypt((&derived[32..]).into(), plain.as_bytes())
            .unwrap();
        STANDARD.encode(sealed)
    }

    #[test]
    fn omp_auth_key_unseals_vault_credentials_and_falls_back_without_a_vault() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let master = [7u8; 32];
        let salt = [9u8; 16];
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("agent/agent.db");
        let sealed = seal(&master, &salt, r#"{"key":"sealed_key","source":"manual"}"#);
        create_salted_agent_db(
            &db_path,
            &[
                Row {
                    id: 1,
                    provider: "opencode-go",
                    data: r#"{"key":"plain_key"}"#,
                    salt: None,
                    disabled: None,
                    updated_at: 50,
                },
                Row {
                    id: 2,
                    provider: "opencode-go",
                    data: &sealed,
                    salt: Some(STANDARD.encode(salt)),
                    disabled: None,
                    updated_at: 100,
                },
            ],
        );
        let key = omp_credential_in_db(&db_path, "opencode-go", &|| Some(master.to_vec()), api_key)
            .map(|(_, key)| key);
        assert_eq!(key.as_deref(), Some("sealed_key"));
        let key =
            omp_credential_in_db(&db_path, "opencode-go", &|| None, api_key).map(|(_, key)| key);
        assert_eq!(key.as_deref(), Some("plain_key"));
    }

    #[test]
    fn grok_selects_the_newest_usable_login_across_and_within_profiles() {
        let dir = tempdir().unwrap();
        let row = |id, data| Row {
            id,
            provider: "xai-oauth",
            data,
            salt: None,
            disabled: None,
            updated_at: id,
        };
        create_salted_agent_db(
            &dir.path().join("agent/agent.db"),
            &[row(10, r#"{"access":"default","expires":120000}"#)],
        );
        create_salted_agent_db(
            &dir.path().join("profiles/work/agent/agent.db"),
            &[
                row(20, r#"{"access":"work","expires":150000}"#),
                row(30, r#"{"access":"expired","expires":100000}"#),
            ],
        );
        for now in [100, 120] {
            assert_eq!(grok_credential(dir.path(), now).unwrap().access, "work");
        }
        assert!(
            grok_credential(dir.path(), 150)
                .err()
                .unwrap()
                .message
                .contains("已过期")
        );
    }

    #[test]
    fn omp_oauth_reads_the_newest_active_access_token_and_its_millisecond_expiry() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let master = [7u8; 32];
        let salt = [9u8; 16];
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("agent/agent.db");
        let sealed = seal(
            &master,
            &salt,
            r#"{"access":"  fresh  ","accountId":" d718938b ","expires":1798032312125}"#,
        );
        create_salted_agent_db(
            &db_path,
            &[
                Row {
                    id: 1,
                    provider: "xai-oauth",
                    data: r#"{"access":"old"}"#,
                    salt: None,
                    disabled: None,
                    updated_at: 50,
                },
                Row {
                    id: 2,
                    provider: "xai-oauth",
                    data: r#"{"access":"deleted"}"#,
                    salt: None,
                    disabled: Some("deleted by user"),
                    updated_at: 400,
                },
                // An API-key row under the same provider is not an OAuth grant.
                Row {
                    id: 3,
                    provider: "xai-oauth",
                    data: r#"{"key":"not_a_token"}"#,
                    salt: None,
                    disabled: None,
                    updated_at: 300,
                },
                Row {
                    id: 4,
                    provider: "xai-oauth",
                    data: &sealed,
                    salt: Some(STANDARD.encode(salt)),
                    disabled: None,
                    updated_at: 200,
                },
            ],
        );
        let (_, credential) =
            omp_credential_in_db(&db_path, "xai-oauth", &|| Some(master.to_vec()), oauth).unwrap();
        assert_eq!(credential.access, "fresh");
        assert_eq!(credential.account.as_deref(), Some("d718938b"));
        assert_eq!(credential.expires, Some(1798032312));
        // Without the vault only the plaintext rows remain: the API-key row is
        // not a grant, so the older token is what is left.
        let (_, fallback) = omp_credential_in_db(&db_path, "xai-oauth", &|| None, oauth).unwrap();
        assert_eq!(fallback.access, "old");
        assert_eq!(fallback.expires, None);
        assert!(omp_credential_in_db(&db_path, "anthropic", &|| None, oauth).is_none());
    }

    #[test]
    fn opencode_go_key_fails_when_both_missing() {
        let omp_dir = tempdir().unwrap();
        let opencode_dir = tempdir().unwrap();
        let err = opencode_go_key(omp_dir.path(), opencode_dir.path()).unwrap_err();
        assert_eq!(err.message, "请先连接 OpenCode Go");
    }
}
