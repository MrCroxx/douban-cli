use crate::error::{DoubanError, Result};
use crate::http::{DESKTOP_UA, DoubanClient, MOBILE_UA};
use crate::models::UserProfile;
use crate::session::{Session, extract_user_id_from_dbcl2, parse_session_input};
use qrcode::{Color, EcLevel, QrCode};
use reqwest::header::{COOKIE, HeaderMap, HeaderValue, ORIGIN, REFERER, SET_COOKIE, USER_AGENT};
use serde::Deserialize;
use std::collections::HashMap;
use std::time::Duration;
use tokio::time::{Instant, sleep};

#[derive(Debug, Clone)]
pub struct QrChallenge {
    pub code: String,
    pub login_url: String,
    pub img_url: Option<String>,
    pub terminal_qr: String,
}

#[derive(Debug, Deserialize)]
struct QrCodeResponse {
    status: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    payload: Option<QrCodePayload>,
}

#[derive(Debug, Deserialize)]
struct QrCodePayload {
    code: String,
    login_url: String,
    #[serde(default)]
    img: Option<String>,
}

#[derive(Debug, Deserialize)]
struct QrStatusResponse {
    status: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    payload: Option<QrStatusPayload>,
}

#[derive(Debug, Deserialize)]
struct QrStatusPayload {
    #[serde(default)]
    login_status: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RexxarUser {
    id: serde_json::Value,
    #[serde(default)]
    uid: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

/// Render a gap-free ANSI background-colored QR code (~35 rows x 70 cols) using double spaces.
/// Pure background colors fill 100% of every cell regardless of terminal font or line-height.
pub fn render_terminal_qr(data: &str) -> Result<String> {
    let code = QrCode::with_error_correction_level(data.as_bytes(), EcLevel::L)
        .map_err(|e| DoubanError::Parse(format!("failed to generate QR code: {e}")))?;
    let width = code.width();
    let colors = code.to_colors();

    let is_dark = |x: isize, y: isize| -> bool {
        if x < 0 || y < 0 || x >= width as isize || y >= width as isize {
            false
        } else {
            colors[(y as usize) * width + (x as usize)] == Color::Dark
        }
    };

    let border: isize = 1;
    let mut out = String::new();
    for y in -border..(width as isize + border) {
        let mut current_dark: Option<bool> = None;
        for x in -border..(width as isize + border) {
            let dark = is_dark(x, y);
            if current_dark != Some(dark) {
                out.push_str(if dark { "\x1b[40m" } else { "\x1b[107m" });
                current_dark = Some(dark);
            }
            out.push_str("  ");
        }
        out.push_str("\x1b[0m\n");
    }
    Ok(out)
}

fn parse_set_cookies(headers: &HeaderMap) -> HashMap<String, String> {
    let mut cookies = HashMap::new();
    for val in headers.get_all(SET_COOKIE) {
        if let Ok(s) = val.to_str()
            && let Some(first) = s.split(';').next()
            && let Some((k, v)) = first.split_once('=')
        {
            let key = k.trim().to_string();
            let value = v.trim().trim_matches('"').to_string();
            if !key.is_empty() && !value.is_empty() && value != "deleted" {
                cookies.insert(key, value);
            }
        }
    }
    cookies
}

/// Verify a `Session` against Douban and enrich `user_id`, `uid`, `name`, and `ck`.
pub async fn verify_and_enrich_session(mut session: Session) -> Result<(Session, UserProfile)> {
    let client = DoubanClient::new(Some(session.clone()))?;

    let mine_url = format!("{}/mine/", client.mobile_base.trim_end_matches('/'));
    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(MOBILE_UA));
    headers.insert(
        COOKIE,
        HeaderValue::from_str(&session.to_cookie_header())
            .map_err(|e| DoubanError::InvalidInput(format!("invalid cookie header: {e}")))?,
    );

    let resp = client
        .no_redirect()
        .get(&mine_url)
        .headers(headers)
        .send()
        .await?;

    let status = resp.status().as_u16();
    let set_cookies = parse_set_cookies(resp.headers());
    if session.ck.is_none()
        && let Some(ck) = set_cookies.get("ck")
    {
        session.ck = Some(ck.clone());
    }
    if session.bid.is_none()
        && let Some(bid) = set_cookies.get("bid")
    {
        session.bid = Some(bid.clone());
    }

    let location = resp
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(ToString::to_string);

    if let Some(ref loc) = location {
        if loc.contains("accounts.douban.com") || loc.contains("/login") {
            return Err(DoubanError::SessionInvalid(
                "Douban rejected the session (redirected to login); please re-authenticate".into(),
            ));
        }
    } else if status == 401 || status == 403 {
        return Err(DoubanError::SessionInvalid(format!(
            "Douban returned HTTP {status} when checking session"
        )));
    }

    if session.ck.is_none() {
        let mut h = HeaderMap::new();
        h.insert(USER_AGENT, HeaderValue::from_static(MOBILE_UA));
        if let Ok(val) = HeaderValue::from_str(&session.to_cookie_header()) {
            h.insert(COOKIE, val);
        }
        if let Ok(r) = client
            .no_redirect()
            .get(format!("{}/", client.mobile_base.trim_end_matches('/')))
            .headers(h)
            .send()
            .await
        {
            let more = parse_set_cookies(r.headers());
            if let Some(ck) = more.get("ck") {
                session.ck = Some(ck.clone());
            }
            if session.bid.is_none()
                && let Some(bid) = more.get("bid")
            {
                session.bid = Some(bid.clone());
            }
        }
    }

    let uid_hint = location
        .as_deref()
        .and_then(extract_people_uid)
        .or_else(|| session.user_id.clone())
        .or_else(|| extract_user_id_from_dbcl2(&session.dbcl2))
        .ok_or_else(|| {
            DoubanError::SessionInvalid("unable to determine user id from session".into())
        })?;

    let authed_client = DoubanClient::new(Some(session.clone()))?;
    let user: RexxarUser = authed_client
        .get_rexxar_json(&format!("user/{uid_hint}"), &[], true)
        .await?;

    let id_str = match user.id {
        serde_json::Value::String(s) => s,
        serde_json::Value::Number(n) => n.to_string(),
        _ => uid_hint.clone(),
    };
    let uid_str = user.uid.unwrap_or_else(|| id_str.clone());
    let name_str = user.name.unwrap_or_else(|| uid_str.clone());
    let profile_url = user
        .url
        .unwrap_or_else(|| format!("https://www.douban.com/people/{uid_str}/"));

    session.user_id = Some(id_str.clone());
    session.uid = Some(uid_str.clone());
    session.name = Some(name_str.clone());
    session.updated_at = chrono::Utc::now();

    let profile = UserProfile {
        id: id_str,
        uid: uid_str,
        name: name_str,
        url: profile_url,
    };

    Ok((session, profile))
}

fn extract_people_uid(location: &str) -> Option<String> {
    let idx = location.find("/people/")?;
    let rest = &location[idx + "/people/".len()..];
    let uid = rest.split('/').next()?.trim();
    if uid.is_empty() {
        None
    } else {
        Some(uid.to_string())
    }
}

/// Pure-HTTP QR code login directly in a headless SSH terminal.
pub async fn login_via_qr<F, S>(
    timeout: Duration,
    mut on_qr: F,
    mut on_status: S,
) -> Result<(Session, UserProfile)>
where
    F: FnMut(&QrChallenge),
    S: FnMut(&str),
{
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .cookie_store(true)
        .build()?;

    let mut collected: HashMap<String, String> = HashMap::new();

    let init_resp = client
        .get("https://accounts.douban.com/passport/login")
        .header(USER_AGENT, DESKTOP_UA)
        .send()
        .await?;
    collected.extend(parse_set_cookies(init_resp.headers()));

    let qr_resp = client
        .post("https://accounts.douban.com/j/mobile/login/qrlogin_code")
        .header(USER_AGENT, DESKTOP_UA)
        .header(REFERER, "https://accounts.douban.com/passport/login")
        .header(ORIGIN, "https://accounts.douban.com")
        .send()
        .await?;
    collected.extend(parse_set_cookies(qr_resp.headers()));

    let qr_body: QrCodeResponse = qr_resp.json().await?;
    if qr_body.status != "success" {
        return Err(DoubanError::Api {
            status: 200,
            message: qr_body
                .description
                .unwrap_or_else(|| "failed to obtain QR login code".into()),
        });
    }
    let payload = qr_body
        .payload
        .ok_or_else(|| DoubanError::Parse("QR login response missing payload".into()))?;

    let terminal_qr = render_terminal_qr(&payload.login_url)?;
    let challenge = QrChallenge {
        code: payload.code.clone(),
        login_url: payload.login_url,
        img_url: payload.img,
        terminal_qr,
    };
    on_qr(&challenge);

    let deadline = Instant::now() + timeout;
    let mut notified_scan = false;

    loop {
        if Instant::now() >= deadline {
            return Err(DoubanError::SessionInvalid(
                "QR code login timed out; please retry".into(),
            ));
        }

        sleep(Duration::from_secs(2)).await;

        let poll_resp = client
            .get("https://accounts.douban.com/j/mobile/login/qrlogin_status")
            .header(USER_AGENT, DESKTOP_UA)
            .header(REFERER, "https://accounts.douban.com/passport/login")
            .query(&[("code", challenge.code.as_str())])
            .send()
            .await?;

        collected.extend(parse_set_cookies(poll_resp.headers()));
        let poll_body: QrStatusResponse = poll_resp.json().await?;
        if poll_body.status != "success" {
            return Err(DoubanError::Api {
                status: 200,
                message: poll_body
                    .description
                    .unwrap_or_else(|| "QR login status check failed".into()),
            });
        }

        let state = poll_body
            .payload
            .and_then(|p| p.login_status)
            .unwrap_or_default();

        match state.as_str() {
            "scan" => {
                if !notified_scan {
                    notified_scan = true;
                    on_status("QR code scanned! Please tap Confirm in the Douban app...");
                }
            }
            "login" => {
                on_status("Login confirmed! Verifying session...");
                let dbcl2 = collected.get("dbcl2").cloned().ok_or_else(|| {
                    DoubanError::SessionInvalid(
                        "QR login succeeded but `dbcl2` cookie was not returned".into(),
                    )
                })?;
                let session = Session::from_cookies(
                    dbcl2,
                    collected.get("ck").cloned(),
                    collected.get("bid").cloned(),
                )?;
                return verify_and_enrich_session(session).await;
            }
            "invalid" | "expired" => {
                return Err(DoubanError::SessionInvalid(
                    "QR code expired; please run `douban-cli login --qr` again".into(),
                ));
            }
            "cancel" => {
                return Err(DoubanError::SessionInvalid(
                    "QR login was cancelled in the Douban app".into(),
                ));
            }
            _ => {}
        }
    }
}

/// Login from compact `db1_...` code, `Copy as cURL`, raw Cookie header, JSON, or Netscape `cookies.txt`.
pub async fn login_via_input(input: &str) -> Result<(Session, UserProfile)> {
    let session = parse_session_input(input)?;
    verify_and_enrich_session(session).await
}
