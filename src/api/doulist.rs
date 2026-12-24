use crate::api::helpers::*;
use crate::error::Result;
use crate::http::DoubanClient;
use crate::models::{DoulistItem, DoulistMeta, DoulistResult, ResponseEnvelope, SubjectKind};
use serde_json::Value;

pub const DEFAULT_DOULIST_ALL_MAX: usize = 10_000;
const PAGE_SIZE: usize = 50;

#[derive(Debug, Clone)]
pub struct DoulistOptions {
    pub start: usize,
    pub limit: usize,
    pub all: bool,
    pub max_items: usize,
    pub kind: Option<SubjectKind>,
    pub query: Option<String>,
}

impl Default for DoulistOptions {
    fn default() -> Self {
        Self {
            start: 0,
            limit: 30,
            all: false,
            max_items: DEFAULT_DOULIST_ALL_MAX,
            kind: None,
            query: None,
        }
    }
}

pub async fn fetch_doulist(
    client: &DoubanClient,
    id_or_url: &str,
    opts: &DoulistOptions,
) -> Result<ResponseEnvelope<DoulistResult>> {
    let id = extract_doulist_id(id_or_url)?;
    let with_auth = client.session().is_some();

    let meta_val: Value = client
        .get_rexxar_json(&format!("doulist/{id}"), &[], with_auth)
        .await?;

    let meta = DoulistMeta {
        id: val_id_str(meta_val.get("id").unwrap_or(&Value::String(id.clone()))),
        title: opt_non_empty_str(meta_val.get("title")).unwrap_or_default(),
        owner: opt_non_empty_str(meta_val.get("owner").and_then(|o| o.get("name"))),
        desc: opt_non_empty_str(meta_val.get("desc")),
        category: opt_non_empty_str(meta_val.get("category")),
        items_count: meta_val
            .get("items_count")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize),
        followers_count: meta_val.get("followers_count").and_then(|v| v.as_u64()),
        create_time: opt_non_empty_str(meta_val.get("create_time")),
        update_time: opt_non_empty_str(meta_val.get("update_time")),
        url: opt_non_empty_str(meta_val.get("url"))
            .unwrap_or_else(|| format!("https://www.douban.com/doulist/{id}/")),
    };

    let target_fetch = if opts.all {
        opts.max_items.max(1)
    } else {
        opts.limit.max(1)
    };

    let mut raw_items = Vec::new();
    let mut cursor = opts.start;
    let mut total: Option<usize> = meta.items_count;
    let mut partial = false;
    let mut warnings = Vec::new();

    while raw_items.len() < target_fetch {
        let remaining = target_fetch - raw_items.len();
        let batch = remaining.min(PAGE_SIZE);
        match client
            .get_rexxar_json::<Value>(
                &format!("doulist/{id}/items"),
                &[("start", cursor.to_string()), ("count", batch.to_string())],
                with_auth,
            )
            .await
        {
            Ok(page) => {
                if let Some(t) = page.get("total").and_then(|v| v.as_u64()) {
                    total = Some(t as usize);
                }
                let parsed = parse_doulist_page(&page);
                let got = parsed.len();
                if got == 0 {
                    break;
                }
                raw_items.extend(parsed);
                cursor += got;
                if let Some(t) = total
                    && cursor >= t
                {
                    break;
                }
                if got < batch {
                    break;
                }
            }
            Err(e) => {
                if raw_items.is_empty() {
                    return Err(e);
                }
                partial = true;
                warnings.push(format!(
                    "failed fetching doulist page at start={cursor}: {e}"
                ));
                break;
            }
        }
    }

    let has_more = total.map(|t| cursor < t).unwrap_or(false) || partial;
    let limited = has_more && raw_items.len() >= target_fetch;

    let filtered = filter_doulist_items(raw_items, opts.kind, opts.query.as_deref());
    if (opts.kind.is_some() || opts.query.is_some()) && limited {
        warnings.push(
            "filters apply only to fetched items; increase --limit or resume with --start"
                .to_string(),
        );
    }

    let mut env = ResponseEnvelope::ok(DoulistResult {
        meta,
        items: filtered,
    });
    env.partial = partial;
    env.warnings = warnings;
    env.limited = limited;
    env.total = total;
    env.next_start = if has_more { Some(cursor) } else { None };
    Ok(env)
}

pub fn parse_doulist_page(page: &Value) -> Vec<DoulistItem> {
    let Some(arr) = page.get("items").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .map(|item| {
            let item_id = val_id_str(item.get("id").unwrap_or(&Value::Null));
            let subject_id = val_id_str(item.get("target_id").unwrap_or(&Value::Null));
            let kind = opt_non_empty_str(item.get("type")).unwrap_or_else(|| "unknown".into());
            let title = opt_non_empty_str(item.get("title")).unwrap_or_default();
            let subtitle = opt_non_empty_str(item.get("subtitle"));
            let (rating, rating_count) = parse_rexxar_rating(item.get("rating"));
            let comment = opt_non_empty_str(item.get("comment"));
            let create_time = opt_non_empty_str(item.get("create_time"));
            let url = opt_non_empty_str(item.get("url")).unwrap_or_else(|| match kind.as_str() {
                "book" => format!("https://book.douban.com/subject/{subject_id}/"),
                "movie" | "tv" => format!("https://movie.douban.com/subject/{subject_id}/"),
                _ => String::new(),
            });
            DoulistItem {
                item_id,
                subject_id,
                kind,
                title,
                subtitle,
                rating,
                rating_count,
                comment,
                create_time,
                url,
            }
        })
        .collect()
}

pub fn filter_doulist_items(
    items: Vec<DoulistItem>,
    kind: Option<SubjectKind>,
    query: Option<&str>,
) -> Vec<DoulistItem> {
    let q_lower = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());

    items
        .into_iter()
        .filter(|item| {
            if let Some(k) = kind {
                let matched = match k {
                    SubjectKind::Movie => item.kind == "movie" || item.kind == "tv",
                    SubjectKind::Book => item.kind == "book",
                };
                if !matched {
                    return false;
                }
            }
            if let Some(ref q) = q_lower {
                let in_title = item.title.to_ascii_lowercase().contains(q);
                let in_sub = item
                    .subtitle
                    .as_deref()
                    .map(|s| s.to_ascii_lowercase().contains(q))
                    .unwrap_or(false);
                let in_comment = item
                    .comment
                    .as_deref()
                    .map(|s| s.to_ascii_lowercase().contains(q))
                    .unwrap_or(false);
                let in_id = item.subject_id == *q;
                if !(in_title || in_sub || in_comment || in_id) {
                    return false;
                }
            }
            true
        })
        .collect()
}
