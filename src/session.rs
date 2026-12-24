use crate::error::{DoubanError, Result};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const AUTH_CODE_PREFIX: &str = "db1_";
pub const ENV_DOUBAN_COOKIE: &str = "DOUBAN_COOKIE";
pub const ENV_DOUBAN_SESSION_PATH: &str = "DOUBAN_SESSION_PATH";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Session {
    pub dbcl2: String,
    #[serde(default)]
    pub ck: Option<String>,
    #[serde(default)]
    pub bid: Option<String>,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub uid: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default = "Utc::now")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CompactAuthPayload {
    d: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    c: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    b: Option<String>,
}

impl Session {
    pub fn from_cookies(dbcl2: String, ck: Option<String>, bid: Option<String>) -> Result<Self> {
        let cleaned = normalize_dbcl2(&dbcl2)?;
        let user_id = extract_user_id_from_dbcl2(&cleaned);
        Ok(Self {
            dbcl2: cleaned,
            ck: ck.and_then(|v| {
                let s = v.trim().trim_matches('"').to_string();
                if s.is_empty() { None } else { Some(s) }
            }),
            bid: bid.and_then(|v| {
                let s = v.trim().trim_matches('"').to_string();
                if s.is_empty() { None } else { Some(s) }
            }),
            user_id,
            uid: None,
            name: None,
            updated_at: Utc::now(),
        })
    }

    /// Encode this session into a compact copyable code (`db1_...`) for headless server import.
    pub fn encode_auth_code(&self) -> Result<String> {
        let payload = CompactAuthPayload {
            d: self.dbcl2.clone(),
            c: self.ck.clone(),
            b: self.bid.clone(),
        };
        let bytes = serde_json::to_vec(&payload)?;
        Ok(format!(
            "{AUTH_CODE_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(bytes)
        ))
    }

    /// Decode a compact `db1_...` code back into a `Session`.
    pub fn decode_auth_code(code: &str) -> Result<Self> {
        let trimmed = code.trim();
        let encoded = trimmed.strip_prefix(AUTH_CODE_PREFIX).ok_or_else(|| {
            DoubanError::InvalidInput(format!(
                "invalid auth code: expected prefix `{AUTH_CODE_PREFIX}`"
            ))
        })?;
        let raw = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|e| DoubanError::InvalidInput(format!("invalid base64 auth code: {e}")))?;
        let payload: CompactAuthPayload = serde_json::from_slice(&raw)
            .map_err(|e| DoubanError::InvalidInput(format!("malformed auth code payload: {e}")))?;
        Self::from_cookies(payload.d, payload.c, payload.b)
    }

    /// Build a `Cookie` request header value suitable for `.douban.com`.
    pub fn to_cookie_header(&self) -> String {
        let mut parts = Vec::new();
        if let Some(ref bid) = self.bid {
            parts.push(format!("bid={bid}"));
        }
        parts.push(format!("dbcl2=\"{}\"", self.dbcl2));
        if let Some(ref ck) = self.ck {
            parts.push(format!("ck={ck}"));
        }
        parts.join("; ")
    }
}

pub fn normalize_dbcl2(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'').trim();
    if trimmed.is_empty() || !trimmed.contains(':') {
        return Err(DoubanError::InvalidInput(
            "invalid `dbcl2` cookie value (expected `<user_id>:<token>`)".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

pub fn extract_user_id_from_dbcl2(dbcl2: &str) -> Option<String> {
    let (id, _) = dbcl2.split_once(':')?;
    let trimmed = id.trim();
    if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
        Some(trimmed.to_string())
    } else {
        None
    }
}

/// Smartly parse cookies from any of:
/// - Compact `db1_...` auth code
/// - `Copy as cURL` command (extracting `-H 'cookie: ...'` or `-b '...'`)
/// - Raw `Cookie:` header string (`bid=...; dbcl2="..."; ck=...`)
/// - JSON array/object (e.g., Cookie-Editor export)
/// - Netscape `cookies.txt` format
pub fn parse_session_input(input: &str) -> Result<Session> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(DoubanError::InvalidInput("empty cookie/code input".into()));
    }

    // 1. Compact auth code `db1_...`
    if trimmed.starts_with(AUTH_CODE_PREFIX) {
        return Session::decode_auth_code(trimmed);
    }

    // 2. JSON array or object
    if (trimmed.starts_with('[') || trimmed.starts_with('{'))
        && let Ok(session) = parse_json_cookies(trimmed)
    {
        return Ok(session);
    }

    // 3. `curl ...` command ("Copy as cURL")
    if (trimmed.starts_with("curl ") || trimmed.contains(" -H ") || trimmed.contains(" -b "))
        && let Some(cookie_str) = extract_cookie_from_curl(trimmed)
    {
        return parse_cookie_header(&cookie_str);
    }

    // 4. Netscape cookies.txt (tab-separated lines)
    if trimmed.lines().any(|l| l.split('\t').count() >= 7)
        && let Ok(session) = parse_netscape_cookies(trimmed)
    {
        return Ok(session);
    }

    // 5. Raw Cookie header or `Cookie: ...` line
    let cleaned = trimmed
        .strip_prefix("Cookie:")
        .or_else(|| trimmed.strip_prefix("cookie:"))
        .unwrap_or(trimmed);
    parse_cookie_header(cleaned)
}

fn parse_cookie_header(header: &str) -> Result<Session> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for pair in header.split(';') {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=') {
            let key = k.trim().to_string();
            let val = v.trim().trim_matches('"').to_string();
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val);
            }
        }
    }

    let dbcl2 = map.remove("dbcl2").ok_or_else(|| {
        DoubanError::InvalidInput(
            "could not find `dbcl2` cookie in input; make sure you are logged into douban.com"
                .into(),
        )
    })?;
    Session::from_cookies(dbcl2, map.remove("ck"), map.remove("bid"))
}

fn extract_cookie_from_curl(curl_cmd: &str) -> Option<String> {
    // Normalize line continuations (`\` + newline)
    let normalized = curl_cmd.replace("\\\r\n", " ").replace("\\\n", " ");

    static HEADER_RE: OnceLock<Regex> = OnceLock::new();
    let header_re = HEADER_RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:-H|--header)\s+(?:'([^']*)'|"([^"]*)")"#).expect("valid regex")
    });
    for caps in header_re.captures_iter(&normalized) {
        let val = caps.get(1).or_else(|| caps.get(2)).map(|m| m.as_str())?;
        let trimmed = val.trim();
        if let Some(rest) = trimmed
            .strip_prefix("cookie:")
            .or_else(|| trimmed.strip_prefix("Cookie:"))
            .or_else(|| trimmed.strip_prefix("COOKIE:"))
        {
            return Some(rest.trim().to_string());
        }
    }

    static COOKIE_FLAG_RE: OnceLock<Regex> = OnceLock::new();
    let flag_re = COOKIE_FLAG_RE.get_or_init(|| {
        Regex::new(r#"(?:-b|--cookie)\s+(?:'([^']*)'|"([^"]*)")"#).expect("valid regex")
    });
    if let Some(caps) = flag_re.captures(&normalized) {
        let val = caps.get(1).or_else(|| caps.get(2)).map(|m| m.as_str())?;
        return Some(val.trim().to_string());
    }

    None
}

fn parse_json_cookies(raw: &str) -> Result<Session> {
    let val: serde_json::Value = serde_json::from_str(raw)?;
    let mut map: BTreeMap<String, String> = BTreeMap::new();

    match val {
        serde_json::Value::Array(items) => {
            for item in items {
                if let (Some(name), Some(value)) = (
                    item.get("name").and_then(|v| v.as_str()),
                    item.get("value").and_then(|v| v.as_str()),
                ) {
                    if let Some(domain) = item.get("domain").and_then(|v| v.as_str())
                        && !domain.contains("douban.com")
                    {
                        continue;
                    }
                    map.insert(name.to_string(), value.trim_matches('"').to_string());
                }
            }
        }
        serde_json::Value::Object(obj) => {
            for key in ["dbcl2", "ck", "bid"] {
                if let Some(v) = obj.get(key).and_then(|v| v.as_str()) {
                    map.insert(key.to_string(), v.trim_matches('"').to_string());
                }
            }
        }
        _ => {}
    }

    let dbcl2 = map
        .remove("dbcl2")
        .ok_or_else(|| DoubanError::InvalidInput("JSON cookies missing `dbcl2`".into()))?;
    Session::from_cookies(dbcl2, map.remove("ck"), map.remove("bid"))
}

fn parse_netscape_cookies(raw: &str) -> Result<Session> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || (line.starts_with('#') && !line.starts_with("#HttpOnly_")) {
            continue;
        }
        let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() >= 7 && cols[0].contains("douban.com") {
            map.insert(cols[5].to_string(), cols[6].trim_matches('"').to_string());
        }
    }
    let dbcl2 = map
        .remove("dbcl2")
        .ok_or_else(|| DoubanError::InvalidInput("Netscape cookies missing `dbcl2`".into()))?;
    Session::from_cookies(dbcl2, map.remove("ck"), map.remove("bid"))
}

pub fn config_dir() -> PathBuf {
    if let Ok(path) = std::env::var(ENV_DOUBAN_SESSION_PATH)
        && let Some(parent) = Path::new(&path).parent()
    {
        return parent.to_path_buf();
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("douban-cli")
}

pub fn session_file_path() -> PathBuf {
    if let Ok(path) = std::env::var(ENV_DOUBAN_SESSION_PATH) {
        return PathBuf::from(path);
    }
    config_dir().join("session.json")
}

/// Load session: `DOUBAN_COOKIE` env var takes precedence over the persisted session file.
pub fn load_session() -> Result<Option<Session>> {
    if let Ok(env_val) = std::env::var(ENV_DOUBAN_COOKIE)
        && !env_val.trim().is_empty()
    {
        return Ok(Some(parse_session_input(&env_val)?));
    }
    load_session_from_path(&session_file_path())
}

pub fn load_session_from_path(path: &Path) -> Result<Option<Session>> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)?;
    let session: Session = serde_json::from_str(&text)
        .map_err(|e| DoubanError::SessionInvalid(format!("corrupted session file: {e}")))?;
    Ok(Some(session))
}

pub fn save_session(session: &Session) -> Result<PathBuf> {
    let path = session_file_path();
    save_session_to_path(session, &path)?;
    Ok(path)
}

pub fn save_session_to_path(session: &Session, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let json = serde_json::to_string_pretty(session)?;
    fs::write(path, json)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

pub fn clear_session() -> Result<bool> {
    let path = session_file_path();
    if path.exists() {
        fs::remove_file(&path)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

pub fn session_file_mode(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::metadata(path).ok()?;
        Some(format!("{:o}", meta.permissions().mode() & 0o777))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}
