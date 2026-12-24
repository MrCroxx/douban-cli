use crate::error::{DoubanError, Result};
use crate::session::Session;
use reqwest::header::{COOKIE, HeaderMap, HeaderValue, ORIGIN, REFERER, USER_AGENT};
use reqwest::redirect::Policy;
use serde::de::DeserializeOwned;
use std::time::Duration;

pub const MOBILE_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_6 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Mobile/15E148 Safari/604.1";
pub const DESKTOP_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone)]
pub struct DoubanClient {
    http: reqwest::Client,
    no_redirect: reqwest::Client,
    session: Option<Session>,
    pub rexxar_base: String,
    pub movie_base: String,
    pub book_base: String,
    pub accounts_base: String,
    pub mobile_base: String,
}

impl DoubanClient {
    pub fn new(session: Option<Session>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(10))
            .cookie_store(true)
            .build()?;

        let no_redirect = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(10))
            .redirect(Policy::none())
            .build()?;

        Ok(Self {
            http,
            no_redirect,
            session,
            rexxar_base: "https://m.douban.com/rexxar/api/v2".to_string(),
            movie_base: "https://movie.douban.com".to_string(),
            book_base: "https://book.douban.com".to_string(),
            accounts_base: "https://accounts.douban.com".to_string(),
            mobile_base: "https://m.douban.com".to_string(),
        })
    }

    pub fn session(&self) -> Option<&Session> {
        self.session.as_ref()
    }

    pub fn require_session(&self) -> Result<&Session> {
        self.session.as_ref().ok_or_else(|| {
            DoubanError::AuthRequired(
                "not logged in; run `douban-cli login --qr`, `douban-cli login --code`, or `douban-cli login --import`".into(),
            )
        })
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn no_redirect(&self) -> &reqwest::Client {
        &self.no_redirect
    }

    fn build_headers(&self, mobile: bool, referer: &str, with_auth: bool) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            USER_AGENT,
            HeaderValue::from_static(if mobile { MOBILE_UA } else { DESKTOP_UA }),
        );
        if let Ok(val) = HeaderValue::from_str(referer) {
            headers.insert(REFERER, val);
        }
        if with_auth
            && let Some(ref sess) = self.session
            && let Ok(val) = HeaderValue::from_str(&sess.to_cookie_header())
        {
            headers.insert(COOKIE, val);
        }
        headers
    }

    /// GET JSON from `m.douban.com/rexxar/api/v2/...`
    pub async fn get_rexxar_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        with_auth: bool,
    ) -> Result<T> {
        let url = format!(
            "{}/{}",
            self.rexxar_base.trim_end_matches('/'),
            path.trim_start_matches('/')
        );
        let referer = format!("{}/", self.mobile_base.trim_end_matches('/'));
        let headers = self.build_headers(true, &referer, with_auth);

        let resp = self
            .http
            .get(&url)
            .headers(headers)
            .query(query)
            .send()
            .await?;
        self.handle_json_response(resp).await
    }

    /// POST form data to `m.douban.com/rexxar/api/v2/...` (requires auth).
    pub async fn post_rexxar_form<T: DeserializeOwned>(
        &self,
        path: &str,
        referer_path: &str,
        form: &[(&str, String)],
    ) -> Result<T> {
        let _ = self.require_session()?;
        let url = format!(
            "{}/{}",
            self.rexxar_base.trim_end_matches('/'),
            path.trim_start_matches('/')
        );
        let referer = format!(
            "{}/{}",
            self.mobile_base.trim_end_matches('/'),
            referer_path.trim_start_matches('/')
        );
        let mut headers = self.build_headers(true, &referer, true);
        if let Ok(origin) = HeaderValue::from_str(self.mobile_base.trim_end_matches('/')) {
            headers.insert(ORIGIN, origin);
        }

        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .form(form)
            .send()
            .await?;
        self.handle_json_response(resp).await
    }

    /// GET JSON from desktop web endpoints (e.g., `movie.douban.com/j/...`).
    pub async fn get_desktop_json<T: DeserializeOwned>(
        &self,
        url: &str,
        referer: &str,
        query: &[(&str, String)],
        with_auth: bool,
    ) -> Result<T> {
        let headers = self.build_headers(false, referer, with_auth);
        let resp = self
            .http
            .get(url)
            .headers(headers)
            .query(query)
            .send()
            .await?;
        self.handle_json_response(resp).await
    }

    /// GET HTML from desktop web endpoints.
    pub async fn get_desktop_html(
        &self,
        url: &str,
        referer: &str,
        with_auth: bool,
    ) -> Result<String> {
        let headers = self.build_headers(false, referer, with_auth);
        let resp = self.http.get(url).headers(headers).send().await?;
        let final_url = resp.url().to_string();
        if final_url.contains("sec.douban.com") {
            return Err(DoubanError::AntiBotBlocked { url: final_url });
        }
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(DoubanError::Api {
                status: status.as_u16(),
                message: truncate_msg(&body),
            });
        }
        if body.contains("sec.douban.com") && body.len() < 4096 {
            return Err(DoubanError::AntiBotBlocked { url: final_url });
        }
        Ok(body)
    }

    /// POST form data to desktop web endpoint (e.g., `movie.douban.com/j/subject/{id}/interest`).
    pub async fn post_desktop_form(
        &self,
        url: &str,
        referer: &str,
        origin: &str,
        form: &[(&str, String)],
    ) -> Result<(u16, String)> {
        let _ = self.require_session()?;
        let mut headers = self.build_headers(false, referer, true);
        if let Ok(orig) = HeaderValue::from_str(origin) {
            headers.insert(ORIGIN, orig);
        }
        let resp = self
            .http
            .post(url)
            .headers(headers)
            .form(form)
            .send()
            .await?;
        let final_url = resp.url().to_string();
        if final_url.contains("sec.douban.com") {
            return Err(DoubanError::AntiBotBlocked { url: final_url });
        }
        let status = resp.status().as_u16();
        let body = resp.text().await?;
        Ok((status, body))
    }

    /// Resolve a redirect without following it (e.g., `book.douban.com/isbn/{isbn}/`).
    pub async fn resolve_redirect(
        &self,
        url: &str,
        with_auth: bool,
    ) -> Result<(u16, Option<String>)> {
        let headers = self.build_headers(false, url, with_auth);
        let resp = self.no_redirect.get(url).headers(headers).send().await?;
        let status = resp.status().as_u16();
        let location = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(ToString::to_string);
        Ok((status, location))
    }

    async fn handle_json_response<T: DeserializeOwned>(
        &self,
        resp: reqwest::Response,
    ) -> Result<T> {
        let final_url = resp.url().to_string();
        if final_url.contains("sec.douban.com") {
            return Err(DoubanError::AntiBotBlocked { url: final_url });
        }
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                let msg = val
                    .get("localized_message")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| val.get("msg").and_then(|v| v.as_str()))
                    .or_else(|| val.get("message").and_then(|v| v.as_str()))
                    .unwrap_or(&text);
                if status.as_u16() == 401
                    || msg == "need_permission"
                    || msg == "invalid_access_token"
                {
                    return Err(DoubanError::SessionInvalid(msg.to_string()));
                }
                return Err(DoubanError::Api {
                    status: status.as_u16(),
                    message: msg.to_string(),
                });
            }
            return Err(DoubanError::Api {
                status: status.as_u16(),
                message: truncate_msg(&text),
            });
        }
        serde_json::from_str(&text)
            .map_err(|e| DoubanError::Parse(format!("{e} (body: {})", truncate_msg(&text))))
    }
}

fn truncate_msg(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= 240 {
        trimmed.to_string()
    } else {
        let short: String = trimmed.chars().take(240).collect();
        format!("{short}...")
    }
}
