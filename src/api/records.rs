use crate::api::helpers::*;
use crate::error::{DoubanError, Result};
use crate::http::DoubanClient;
use crate::models::{RecordStats, RecordStatus, ResponseEnvelope, SubjectKind, UserRecord};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Write;

const PAGE_SIZE: usize = 50;
pub const DEFAULT_RECORDS_ALL_MAX: usize = 10_000;

#[derive(Debug, Clone)]
pub struct RecordQueryOptions {
    pub user: Option<String>,
    pub kind: SubjectKind,
    pub status: Option<RecordStatus>,
    pub start: usize,
    pub limit: usize,
    pub all: bool,
    pub max_items: usize,
    pub from_date: Option<String>,
    pub to_date: Option<String>,
    pub min_rating: Option<u8>,
    pub max_rating: Option<u8>,
    pub query: Option<String>,
    pub tag: Option<String>,
}

impl Default for RecordQueryOptions {
    fn default() -> Self {
        Self {
            user: None,
            kind: SubjectKind::Movie,
            status: Some(RecordStatus::Collect),
            start: 0,
            limit: 30,
            all: false,
            max_items: DEFAULT_RECORDS_ALL_MAX,
            from_date: None,
            to_date: None,
            min_rating: None,
            max_rating: None,
            query: None,
            tag: None,
        }
    }
}

pub fn resolve_target_user(
    client: &DoubanClient,
    explicit_user: Option<&str>,
) -> Result<(String, bool)> {
    if let Some(u) = explicit_user.map(str::trim).filter(|s| !s.is_empty()) {
        // Explicit public user query does not require auth (though sends auth if logged in).
        return Ok((u.to_string(), client.session().is_some()));
    }
    let session = client.require_session()?;
    let id = session
        .uid
        .clone()
        .or_else(|| session.user_id.clone())
        .ok_or_else(|| {
            DoubanError::SessionInvalid(
                "logged-in session is missing user id; run `douban-cli auth status`".into(),
            )
        })?;
    Ok((id, true))
}

pub async fn fetch_records(
    client: &DoubanClient,
    opts: &RecordQueryOptions,
) -> Result<ResponseEnvelope<Vec<UserRecord>>> {
    let (user_id, with_auth) = resolve_target_user(client, opts.user.as_deref())?;

    let statuses: Vec<RecordStatus> = match opts.status {
        Some(s) => vec![s],
        None => vec![RecordStatus::Collect, RecordStatus::Do, RecordStatus::Wish],
    };

    let target_fetch = if opts.all {
        opts.max_items.max(1)
    } else {
        opts.limit.max(1)
    };

    let mut raw_records = Vec::new();
    let mut partial = false;
    let mut warnings = Vec::new();
    let mut total_acc: usize = 0;
    let mut has_total = false;
    let mut next_start: Option<usize> = None;

    for (status_idx, status) in statuses.iter().enumerate() {
        let mut cursor = if status_idx == 0 { opts.start } else { 0 };
        let mut status_total: Option<usize> = None;

        while raw_records.len() < target_fetch {
            let remaining = target_fetch - raw_records.len();
            let batch = remaining.min(PAGE_SIZE);

            match client
                .get_rexxar_json::<Value>(
                    &format!("user/{user_id}/interests"),
                    &[
                        ("type", opts.kind.as_str().to_string()),
                        ("status", status.rexxar_name().to_string()),
                        ("start", cursor.to_string()),
                        ("count", batch.to_string()),
                    ],
                    with_auth,
                )
                .await
            {
                Ok(page) => {
                    if let Some(t) = page.get("total").and_then(|v| v.as_u64()) {
                        if status_total.is_none() {
                            total_acc += t as usize;
                            has_total = true;
                        }
                        status_total = Some(t as usize);
                    }
                    let parsed = parse_user_interests_page(&page, opts.kind);
                    let got = parsed.len();
                    if got == 0 {
                        break;
                    }
                    raw_records.extend(parsed);
                    cursor += got;

                    if let Some(t) = status_total
                        && cursor >= t
                    {
                        break;
                    }
                    if got < batch {
                        break;
                    }
                }
                Err(e) => {
                    if raw_records.is_empty() && statuses.len() == 1 {
                        return Err(e);
                    }
                    partial = true;
                    warnings.push(format!(
                        "failed fetching {} records at start={cursor}: {e}",
                        status.web_name()
                    ));
                    if statuses.len() == 1 {
                        next_start = Some(cursor);
                    }
                    break;
                }
            }
        }

        if statuses.len() == 1
            && let Some(t) = status_total
            && cursor < t
        {
            next_start = Some(cursor);
        }
    }

    let has_filters = opts.from_date.is_some()
        || opts.to_date.is_some()
        || opts.min_rating.is_some()
        || opts.max_rating.is_some()
        || opts.query.is_some()
        || opts.tag.is_some();

    let limited = next_start.is_some()
        || (has_total && raw_records.len() < total_acc && raw_records.len() >= target_fetch);
    let filtered = filter_records(raw_records, opts);

    if has_filters && limited {
        warnings.push(
            "filters apply only to fetched records; increase --limit, pass --all, or resume with --start"
                .to_string(),
        );
    }

    let mut env = ResponseEnvelope::ok(filtered);
    env.partial = partial;
    env.warnings = warnings;
    env.limited = limited;
    env.total = if has_total { Some(total_acc) } else { None };
    env.next_start = next_start;
    Ok(env)
}

pub fn parse_user_interests_page(page: &Value, kind: SubjectKind) -> Vec<UserRecord> {
    let Some(arr) = page.get("interests").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let subject = item.get("subject")?;
            let subject_id = val_id_str(subject.get("id").unwrap_or(&Value::Null));
            if subject_id.is_empty() {
                return None;
            }
            let title = opt_non_empty_str(subject.get("title"));
            let year = opt_non_empty_str(subject.get("year")).or_else(|| {
                parse_str_list(subject.get("pubdate"))
                    .first()
                    .and_then(|d| d.split('-').next())
                    .map(ToString::to_string)
            });
            parse_user_record_from_interest(item, &subject_id, kind, title, year)
        })
        .collect()
}

pub fn filter_records(records: Vec<UserRecord>, opts: &RecordQueryOptions) -> Vec<UserRecord> {
    let q_lower = opts
        .query
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    let tag_lower = opts
        .tag
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());

    records
        .into_iter()
        .filter(|r| {
            if let Some(ref from) = opts.from_date {
                let Some(date_prefix) = r.create_time.as_deref().and_then(|d| d.get(..10)) else {
                    return false;
                };
                if date_prefix < from.as_str() {
                    return false;
                }
            }
            if let Some(ref to) = opts.to_date {
                let Some(date_prefix) = r.create_time.as_deref().and_then(|d| d.get(..10)) else {
                    return false;
                };
                if date_prefix > to.as_str() {
                    return false;
                }
            }
            if let Some(min_r) = opts.min_rating {
                match r.rating {
                    Some(val) if val >= min_r => {}
                    _ => return false,
                }
            }
            if let Some(max_r) = opts.max_rating {
                match r.rating {
                    Some(val) if val <= max_r => {}
                    _ => return false,
                }
            }
            if let Some(ref tag) = tag_lower
                && !r.tags.iter().any(|t| t.to_ascii_lowercase() == *tag)
            {
                return false;
            }
            if let Some(ref q) = q_lower {
                let in_title = r
                    .title
                    .as_deref()
                    .map(|s| s.to_ascii_lowercase().contains(q))
                    .unwrap_or(false);
                let in_comment = r
                    .comment
                    .as_deref()
                    .map(|s| s.to_ascii_lowercase().contains(q))
                    .unwrap_or(false);
                let in_tags = r.tags.iter().any(|t| t.to_ascii_lowercase().contains(q));
                let in_id = r.subject_id == *q;
                if !(in_title || in_comment || in_tags || in_id) {
                    return false;
                }
            }
            true
        })
        .collect()
}

pub fn compute_stats(
    user: &str,
    kind: SubjectKind,
    status: Option<RecordStatus>,
    records: &[UserRecord],
) -> RecordStats {
    let mut rating_distribution: BTreeMap<u8, usize> = BTreeMap::new();
    for star in 1..=5 {
        rating_distribution.insert(star, 0);
    }
    let mut by_year: BTreeMap<String, usize> = BTreeMap::new();
    let mut tag_counts: BTreeMap<String, usize> = BTreeMap::new();

    let mut rated_count: usize = 0;
    let mut rating_sum: u64 = 0;

    for r in records {
        if let Some(star) = r.rating {
            rated_count += 1;
            rating_sum += u64::from(star);
            *rating_distribution.entry(star).or_insert(0) += 1;
        }
        if let Some(year) = r.create_time.as_deref().and_then(|d| d.get(..4))
            && year.chars().all(|c| c.is_ascii_digit())
        {
            *by_year.entry(year.to_string()).or_insert(0) += 1;
        }
        for t in &r.tags {
            *tag_counts.entry(t.clone()).or_insert(0) += 1;
        }
    }

    let average_rating = if rated_count > 0 {
        Some((rating_sum as f64 / rated_count as f64 * 100.0).round() / 100.0)
    } else {
        None
    };

    let mut top_tags: Vec<(String, usize)> = tag_counts.into_iter().collect();
    top_tags.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top_tags.truncate(20);

    RecordStats {
        user: user.to_string(),
        kind,
        status,
        total_fetched: records.len(),
        rated_count,
        average_rating,
        rating_distribution,
        by_year,
        top_tags,
    }
}

pub fn write_records_csv<W: Write>(records: &[UserRecord], writer: W) -> Result<()> {
    let mut wtr = csv::Writer::from_writer(writer);
    wtr.write_record([
        "subject_id",
        "kind",
        "title",
        "year",
        "status",
        "rating",
        "comment",
        "tags",
        "is_private",
        "create_time",
        "subject_url",
    ])?;

    for r in records {
        wtr.write_record([
            r.subject_id.as_str(),
            r.kind.as_str(),
            r.title.as_deref().unwrap_or(""),
            r.year.as_deref().unwrap_or(""),
            r.status.web_name(),
            &r.rating.map(|v| v.to_string()).unwrap_or_default(),
            r.comment.as_deref().unwrap_or(""),
            &r.tags.join(" "),
            if r.is_private { "true" } else { "false" },
            r.create_time.as_deref().unwrap_or(""),
            r.subject_url.as_str(),
        ])?;
    }
    wtr.flush()?;
    Ok(())
}
