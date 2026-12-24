use crate::error::{DoubanError, Result};
use crate::models::{ChartItem, RecordStatus, ReviewItem, ShortComment, SubjectKind, UserRecord};
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

/// Extract a numeric subject ID from a raw ID or Douban URL (`.../subject/1292052/...`).
pub fn extract_subject_id(input: &str) -> Result<String> {
    let trimmed = input.trim();
    if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
        return Ok(trimmed.to_string());
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"/subject/(\d+)").expect("valid regex"));
    if let Some(caps) = re.captures(trimmed) {
        return Ok(caps[1].to_string());
    }
    Err(DoubanError::InvalidInput(format!(
        "invalid subject id or URL: `{input}`"
    )))
}

/// Extract a numeric doulist ID from a raw ID or URL (`.../doulist/240962/...`).
pub fn extract_doulist_id(input: &str) -> Result<String> {
    let trimmed = input.trim();
    if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
        return Ok(trimmed.to_string());
    }
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"/doulist/(\d+)").expect("valid regex"));
    if let Some(caps) = re.captures(trimmed) {
        return Ok(caps[1].to_string());
    }
    Err(DoubanError::InvalidInput(format!(
        "invalid doulist id or URL: `{input}`"
    )))
}

/// Normalize an ISBN string if `input` looks like an ISBN-10 or ISBN-13.
pub fn normalize_isbn(input: &str) -> Option<String> {
    let cleaned: String = input
        .trim()
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .collect();
    if cleaned.len() == 13 && cleaned.chars().all(|c| c.is_ascii_digit()) {
        return Some(cleaned);
    }
    if cleaned.len() == 10
        && cleaned[..9].chars().all(|c| c.is_ascii_digit())
        && matches!(cleaned.as_bytes()[9], b'0'..=b'9' | b'X' | b'x')
    {
        return Some(cleaned.to_ascii_uppercase());
    }
    None
}

pub fn val_id_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

pub fn opt_non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

pub fn parse_str_list(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|item| {
                if let Some(s) = item.as_str() {
                    let t = s.trim();
                    if t.is_empty() {
                        None
                    } else {
                        Some(t.to_string())
                    }
                } else {
                    opt_non_empty_str(item.get("name"))
                }
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Extract `(rating_value, rating_count)` from a Rexxar `rating` object.
/// Unknown or unrated scores are returned as `None` (never fabricated as `0.0`).
pub fn parse_rexxar_rating(rating_obj: Option<&Value>) -> (Option<f64>, Option<u64>) {
    let Some(obj) = rating_obj.and_then(|v| v.as_object()) else {
        return (None, None);
    };
    let count = obj.get("count").and_then(|v| v.as_u64());
    let value = obj.get("value").and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
    });
    let normalized_val = match value {
        Some(val) if val > 0.0 => Some(val),
        _ => None,
    };
    let normalized_count = match count {
        Some(c) if c > 0 || normalized_val.is_some() => Some(c),
        _ => None,
    };
    (normalized_val, normalized_count)
}

/// Extract a 1..=5 integer star rating from a user interest/review `rating` object.
pub fn parse_star_rating(rating_obj: Option<&Value>) -> Option<u8> {
    let obj = rating_obj?.as_object()?;
    let val = obj
        .get("value")
        .and_then(|v| v.as_f64())
        .or_else(|| obj.get("star_count").and_then(|v| v.as_f64()))?;
    let rounded = val.round() as i64;
    if (1..=5).contains(&rounded) {
        Some(rounded as u8)
    } else {
        None
    }
}

/// Parse a Rexxar `interest` object (attached to a subject or from `/user/{uid}/interests`).
pub fn parse_user_record_from_interest(
    interest: &Value,
    subject_id: &str,
    kind: SubjectKind,
    title: Option<String>,
    year: Option<String>,
) -> Option<UserRecord> {
    if interest.is_null() {
        return None;
    }
    let status_str = interest.get("status").and_then(|v| v.as_str())?;
    let status = RecordStatus::parse(status_str)?;
    let rating = parse_star_rating(interest.get("rating"));
    let comment = opt_non_empty_str(interest.get("comment"));
    let tags = parse_str_list(interest.get("tags"));
    let is_private = interest
        .get("is_private")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let create_time = opt_non_empty_str(interest.get("create_time"));

    let subject_url = match kind {
        SubjectKind::Movie => format!("https://movie.douban.com/subject/{subject_id}/"),
        SubjectKind::Book => format!("https://book.douban.com/subject/{subject_id}/"),
    };

    Some(UserRecord {
        subject_id: subject_id.to_string(),
        kind,
        title,
        year,
        subject_url,
        status,
        rating,
        comment,
        tags,
        is_private,
        create_time,
    })
}

pub fn parse_collection_items(
    val: &Value,
    start: usize,
    default_kind: SubjectKind,
) -> Vec<ChartItem> {
    let Some(items) = val
        .get("subject_collection_items")
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    items
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let id = val_id_str(item.get("id").unwrap_or(&Value::Null));
            let title = opt_non_empty_str(item.get("title")).unwrap_or_default();
            let year = opt_non_empty_str(item.get("year"));
            let (rating, rating_count) = parse_rexxar_rating(item.get("rating"));
            let subtitle = opt_non_empty_str(item.get("card_subtitle"))
                .or_else(|| opt_non_empty_str(item.get("info")));
            let info = opt_non_empty_str(item.get("description"))
                .or_else(|| opt_non_empty_str(item.get("episodes_info")));
            let kind_str = item
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or(default_kind.as_str());
            let url = opt_non_empty_str(item.get("url")).unwrap_or_else(|| match kind_str {
                "book" => format!("https://book.douban.com/subject/{id}/"),
                _ => format!("https://movie.douban.com/subject/{id}/"),
            });
            let rank = item
                .get("rank")
                .and_then(|v| v.as_u64())
                .map(|r| r as usize)
                .or(Some(start + idx + 1));

            ChartItem {
                rank,
                id,
                title,
                year,
                rating,
                rating_count,
                subtitle,
                info,
                url,
            }
        })
        .collect()
}

pub fn parse_short_comments(val: &Value) -> (Vec<ShortComment>, Option<usize>) {
    let total = val
        .get("total")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    let items = val
        .get("interests")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|item| ShortComment {
                    id: val_id_str(item.get("id").unwrap_or(&Value::Null)),
                    author: opt_non_empty_str(item.get("user").and_then(|u| u.get("name")))
                        .unwrap_or_else(|| "匿名用户".into()),
                    author_uid: opt_non_empty_str(item.get("user").and_then(|u| u.get("uid"))),
                    rating: parse_star_rating(item.get("rating")),
                    status: opt_non_empty_str(item.get("status")),
                    comment: opt_non_empty_str(item.get("comment")).unwrap_or_default(),
                    vote_count: item.get("vote_count").and_then(|v| v.as_u64()),
                    create_time: opt_non_empty_str(item.get("create_time")),
                    ip_location: opt_non_empty_str(item.get("ip_location")),
                })
                .collect()
        })
        .unwrap_or_default();
    (items, total)
}

pub fn parse_reviews(val: &Value, kind: SubjectKind) -> (Vec<ReviewItem>, Option<usize>) {
    let total = val
        .get("total")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    let items = val
        .get("reviews")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|item| {
                    let id = val_id_str(item.get("id").unwrap_or(&Value::Null));
                    let url = opt_non_empty_str(item.get("url")).unwrap_or_else(|| match kind {
                        SubjectKind::Movie => format!("https://movie.douban.com/review/{id}/"),
                        SubjectKind::Book => format!("https://book.douban.com/review/{id}/"),
                    });
                    ReviewItem {
                        id,
                        title: opt_non_empty_str(item.get("title")).unwrap_or_default(),
                        author: opt_non_empty_str(item.get("user").and_then(|u| u.get("name")))
                            .unwrap_or_else(|| "匿名用户".into()),
                        rating: parse_star_rating(item.get("rating")),
                        summary: opt_non_empty_str(item.get("abstract")).unwrap_or_default(),
                        useful_count: item.get("useful_count").and_then(|v| v.as_u64()),
                        comments_count: item.get("comments_count").and_then(|v| v.as_u64()),
                        create_time: opt_non_empty_str(item.get("create_time")),
                        url,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    (items, total)
}
