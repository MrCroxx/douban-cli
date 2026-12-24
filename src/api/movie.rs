use crate::api::helpers::*;
use crate::error::{DoubanError, Result};
use crate::http::DoubanClient;
use crate::models::{
    ChartItem, MovieDetail, RatingSummary, ResponseEnvelope, ReviewItem, SearchItem, ShortComment,
    SubjectKind, TypeRank,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;

#[derive(Debug, Deserialize)]
struct SuggestMovieItem {
    id: String,
    title: String,
    #[serde(default)]
    sub_title: Option<String>,
    #[serde(default)]
    year: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    img: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SearchSubjectsResp {
    #[serde(default)]
    subjects: Vec<SearchSubjectItem>,
}

#[derive(Debug, Deserialize)]
struct SearchSubjectItem {
    id: String,
    title: String,
    #[serde(default)]
    rate: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    episodes_info: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TopListItem {
    id: String,
    title: String,
    #[serde(default)]
    score: Option<String>,
    #[serde(default)]
    vote_count: Option<u64>,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    regions: Vec<String>,
    #[serde(default)]
    types: Vec<String>,
    #[serde(default)]
    actors: Vec<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    rank: Option<usize>,
}

/// Map Chinese/English genre name or numeric Douban genre ID to Douban's chart type code.
pub fn resolve_genre_code(input: &str) -> Result<u32> {
    let trimmed = input.trim();
    if let Ok(code) = trimmed.parse::<u32>() {
        return Ok(code);
    }
    let code = match trimmed.to_ascii_lowercase().as_str() {
        "剧情" | "drama" => 11,
        "喜剧" | "comedy" => 24,
        "动作" | "action" => 5,
        "爱情" | "romance" => 13,
        "科幻" | "sci-fi" | "scifi" => 17,
        "动画" | "animation" | "anime" => 25,
        "悬疑" | "mystery" => 10,
        "惊悚" | "thriller" => 19,
        "恐怖" | "horror" => 20,
        "纪录片" | "documentary" => 1,
        "短片" | "short" => 23,
        "情色" | "erotic" => 6,
        "音乐" | "music" => 14,
        "歌舞" | "musical" => 7,
        "家庭" | "family" => 28,
        "儿童" | "kids" => 8,
        "传记" | "biography" => 2,
        "历史" | "history" => 4,
        "战争" | "war" => 22,
        "犯罪" | "crime" => 3,
        "西部" | "western" => 27,
        "奇幻" | "fantasy" => 16,
        "冒险" | "adventure" => 15,
        "灾难" | "disaster" => 12,
        "武侠" | "wuxia" => 29,
        "古装" | "costume" => 30,
        "运动" | "sport" => 18,
        "黑色电影" | "noir" => 31,
        _ => {
            return Err(DoubanError::InvalidInput(format!(
                "unknown movie genre `{input}`; examples: 科幻, 剧情, 喜剧, 动作, 悬疑, 动画, 犯罪, 纪录片 (or numeric genre code)"
            )));
        }
    };
    Ok(code)
}

pub async fn search(
    client: &DoubanClient,
    query: &str,
    limit: usize,
) -> Result<ResponseEnvelope<Vec<SearchItem>>> {
    let q = query.trim();
    if q.is_empty() {
        return Err(DoubanError::InvalidInput(
            "search query cannot be empty".into(),
        ));
    }

    let mut results = Vec::new();
    let mut seen = HashSet::new();
    let mut warnings = Vec::new();

    // Primary: Rexxar search (includes ratings and rich subtitles)
    match client
        .get_rexxar_json::<Value>(
            "search",
            &[
                ("q", q.to_string()),
                ("type", "movie".to_string()),
                ("start", "0".to_string()),
                ("count", limit.clamp(1, 50).to_string()),
            ],
            false,
        )
        .await
    {
        Ok(val) => {
            if let Some(items) = val
                .get("subjects")
                .and_then(|s| s.get("items"))
                .and_then(|a| a.as_array())
            {
                for entry in items {
                    let target_type = entry
                        .get("target_type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if target_type != "movie" && target_type != "tv" {
                        continue;
                    }
                    let Some(target) = entry.get("target") else {
                        continue;
                    };
                    let id = val_id_str(target.get("id").unwrap_or(&Value::Null));
                    if id.is_empty() || !seen.insert(id.clone()) {
                        continue;
                    }
                    let (rating, rating_count) = parse_rexxar_rating(target.get("rating"));
                    results.push(SearchItem {
                        title: opt_non_empty_str(target.get("title")).unwrap_or_default(),
                        subtitle: opt_non_empty_str(target.get("card_subtitle")),
                        year: opt_non_empty_str(target.get("year")),
                        kind: target_type.to_string(),
                        rating,
                        rating_count,
                        author: None,
                        url: format!("https://movie.douban.com/subject/{id}/"),
                        cover_url: opt_non_empty_str(target.get("cover_url")),
                        id,
                    });
                }
            }
        }
        Err(e) => warnings.push(format!("rexxar search fallback triggered: {e}")),
    }

    // Supplement with `movie.douban.com/j/subject_suggest` (catches upcoming/exact title matches)
    if results.len() < limit {
        let suggest_url = format!(
            "{}/j/subject_suggest",
            client.movie_base.trim_end_matches('/')
        );
        match client
            .get_desktop_json::<Vec<SuggestMovieItem>>(
                &suggest_url,
                &format!("{}/", client.movie_base.trim_end_matches('/')),
                &[("q", q.to_string())],
                false,
            )
            .await
        {
            Ok(items) => {
                for item in items {
                    if item.id.is_empty() || !seen.insert(item.id.clone()) {
                        continue;
                    }
                    results.push(SearchItem {
                        url: item.url.unwrap_or_else(|| {
                            format!("https://movie.douban.com/subject/{}/", item.id)
                        }),
                        id: item.id,
                        title: item.title,
                        subtitle: item.sub_title.filter(|s| !s.trim().is_empty()),
                        year: item.year.filter(|s| !s.trim().is_empty()),
                        kind: item.kind.unwrap_or_else(|| "movie".into()),
                        rating: None,
                        rating_count: None,
                        author: None,
                        cover_url: item.img,
                    });
                }
            }
            Err(e) => warnings.push(format!("movie suggest lookup failed: {e}")),
        }
    }

    let total = Some(results.len());
    let limited = results.len() > limit;
    results.truncate(limit);

    let mut env = ResponseEnvelope::ok(results);
    env.partial = !warnings.is_empty() && !env.data.is_empty();
    env.warnings = warnings;
    env.limited = limited;
    env.total = total;
    Ok(env)
}

pub async fn detail(
    client: &DoubanClient,
    id_or_url: &str,
) -> Result<ResponseEnvelope<MovieDetail>> {
    let id = extract_subject_id(id_or_url)?;
    let with_auth = client.session().is_some();
    let val: Value = client
        .get_rexxar_json(&format!("movie/{id}"), &[], with_auth)
        .await?;

    let (rating, rating_count) = parse_rexxar_rating(val.get("rating"));
    let title = opt_non_empty_str(val.get("title")).unwrap_or_default();
    let year = opt_non_empty_str(val.get("year"));
    let my_record = val.get("interest").and_then(|i| {
        parse_user_record_from_interest(
            i,
            &id,
            SubjectKind::Movie,
            Some(title.clone()),
            year.clone(),
        )
    });

    let detail = MovieDetail {
        id: val_id_str(val.get("id").unwrap_or(&Value::String(id.clone()))),
        title,
        original_title: opt_non_empty_str(val.get("original_title")),
        year,
        subtype: opt_non_empty_str(val.get("subtype"))
            .or_else(|| opt_non_empty_str(val.get("type")))
            .unwrap_or_else(|| "movie".into()),
        is_tv: val.get("is_tv").and_then(|v| v.as_bool()).unwrap_or(false),
        rating,
        rating_count,
        directors: parse_str_list(val.get("directors")),
        actors: parse_str_list(val.get("actors")),
        genres: parse_str_list(val.get("genres")),
        countries: parse_str_list(val.get("countries")),
        languages: parse_str_list(val.get("languages")),
        pubdates: parse_str_list(val.get("pubdate")),
        durations: parse_str_list(val.get("durations")),
        episodes_count: val
            .get("episodes_count")
            .and_then(|v| v.as_u64())
            .filter(|n| *n > 0)
            .map(|n| n as u32),
        aka: parse_str_list(val.get("aka")),
        intro: opt_non_empty_str(val.get("intro")),
        comment_count: val.get("comment_count").and_then(|v| v.as_u64()),
        review_count: val.get("review_count").and_then(|v| v.as_u64()),
        url: opt_non_empty_str(val.get("url"))
            .unwrap_or_else(|| format!("https://movie.douban.com/subject/{id}/")),
        cover_url: opt_non_empty_str(val.get("cover_url"))
            .or_else(|| opt_non_empty_str(val.get("pic").and_then(|p| p.get("large")))),
        my_record,
    };

    Ok(ResponseEnvelope::ok(detail))
}

pub async fn hot_or_tv(
    client: &DoubanClient,
    is_tv: bool,
    tag: &str,
    limit: usize,
    start: usize,
) -> Result<ResponseEnvelope<Vec<ChartItem>>> {
    let url = format!(
        "{}/j/search_subjects",
        client.movie_base.trim_end_matches('/')
    );
    let resp: SearchSubjectsResp = client
        .get_desktop_json(
            &url,
            &format!("{}/explore", client.movie_base.trim_end_matches('/')),
            &[
                ("type", if is_tv { "tv" } else { "movie" }.to_string()),
                ("tag", tag.to_string()),
                ("sort", "recommend".to_string()),
                ("page_limit", limit.clamp(1, 50).to_string()),
                ("page_start", start.to_string()),
            ],
            false,
        )
        .await?;

    let items: Vec<ChartItem> = resp
        .subjects
        .into_iter()
        .enumerate()
        .map(|(i, s)| {
            let rating = s
                .rate
                .as_deref()
                .and_then(|r| r.parse::<f64>().ok())
                .filter(|v| *v > 0.0);
            ChartItem {
                rank: Some(start + i + 1),
                url: s
                    .url
                    .unwrap_or_else(|| format!("https://movie.douban.com/subject/{}/", s.id)),
                id: s.id,
                title: s.title,
                year: None,
                rating,
                rating_count: None,
                subtitle: None,
                info: s.episodes_info.filter(|e| !e.trim().is_empty()),
            }
        })
        .collect();

    let count = items.len();
    let mut env = ResponseEnvelope::ok(items);
    if count >= limit {
        env.next_start = Some(start + count);
    }
    Ok(env)
}

pub async fn rank_by_genre(
    client: &DoubanClient,
    genre: &str,
    limit: usize,
    start: usize,
) -> Result<ResponseEnvelope<Vec<ChartItem>>> {
    let code = resolve_genre_code(genre)?;
    let url = format!(
        "{}/j/chart/top_list",
        client.movie_base.trim_end_matches('/')
    );
    let rows: Vec<TopListItem> = client
        .get_desktop_json(
            &url,
            &format!("{}/typerank", client.movie_base.trim_end_matches('/')),
            &[
                ("type", code.to_string()),
                ("interval_id", "100:90".to_string()),
                ("action", String::new()),
                ("start", start.to_string()),
                ("limit", limit.clamp(1, 100).to_string()),
            ],
            false,
        )
        .await?;

    let items: Vec<ChartItem> = rows
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let year = r
                .release_date
                .as_deref()
                .and_then(|d| d.split('-').next())
                .filter(|y| y.len() == 4)
                .map(ToString::to_string);
            let rating = r
                .score
                .as_deref()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| *v > 0.0);
            let mut sub_parts = Vec::new();
            if !r.regions.is_empty() {
                sub_parts.push(r.regions.join(" "));
            }
            if !r.types.is_empty() {
                sub_parts.push(r.types.join(" "));
            }
            let actors_short: Vec<&str> = r.actors.iter().take(3).map(String::as_str).collect();
            if !actors_short.is_empty() {
                sub_parts.push(actors_short.join(" / "));
            }
            ChartItem {
                rank: r.rank.or(Some(start + i + 1)),
                url: r
                    .url
                    .unwrap_or_else(|| format!("https://movie.douban.com/subject/{}/", r.id)),
                id: r.id,
                title: r.title,
                year,
                rating,
                rating_count: r.vote_count,
                subtitle: if sub_parts.is_empty() {
                    None
                } else {
                    Some(sub_parts.join(" / "))
                },
                info: r.release_date,
            }
        })
        .collect();

    let count = items.len();
    let mut env = ResponseEnvelope::ok(items);
    if count >= limit {
        env.next_start = Some(start + count);
    }
    Ok(env)
}

pub async fn subject_collection(
    client: &DoubanClient,
    slug: &str,
    start: usize,
    limit: usize,
    kind: SubjectKind,
) -> Result<ResponseEnvelope<Vec<ChartItem>>> {
    let val: Value = client
        .get_rexxar_json(
            &format!("subject_collection/{slug}/items"),
            &[
                ("start", start.to_string()),
                ("count", limit.clamp(1, 50).to_string()),
            ],
            false,
        )
        .await?;

    let total = val
        .get("total")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    let items = parse_collection_items(&val, start, kind);
    let next = start + items.len();

    let mut env = ResponseEnvelope::ok(items);
    env.total = total;
    if let Some(t) = total
        && next < t
    {
        env.next_start = Some(next);
        env.limited = true;
    }
    Ok(env)
}

pub async fn top250(
    client: &DoubanClient,
    page: usize,
    limit: usize,
) -> Result<ResponseEnvelope<Vec<ChartItem>>> {
    let page = page.max(1);
    let count = limit.clamp(1, 50);
    let start = (page - 1) * count;
    subject_collection(client, "movie_top250", start, count, SubjectKind::Movie).await
}

pub async fn weekly(
    client: &DoubanClient,
    limit: usize,
) -> Result<ResponseEnvelope<Vec<ChartItem>>> {
    subject_collection(client, "movie_weekly_best", 0, limit, SubjectKind::Movie).await
}

pub async fn coming(
    client: &DoubanClient,
    limit: usize,
) -> Result<ResponseEnvelope<Vec<ChartItem>>> {
    subject_collection(client, "movie_soon", 0, limit, SubjectKind::Movie).await
}

pub async fn rating(
    client: &DoubanClient,
    id_or_url: &str,
) -> Result<ResponseEnvelope<RatingSummary>> {
    let id = extract_subject_id(id_or_url)?;
    let rating_path = format!("movie/{id}/rating");
    let detail_path = format!("movie/{id}");
    let (rating_res, detail_res) = tokio::join!(
        client.get_rexxar_json::<Value>(&rating_path, &[], false),
        client.get_rexxar_json::<Value>(&detail_path, &[], false),
    );
    let rating_val = rating_res?;
    let mut warnings = Vec::new();
    let (title, value, count) = match detail_res {
        Ok(d) => {
            let (v, c) = parse_rexxar_rating(d.get("rating"));
            (opt_non_empty_str(d.get("title")), v, c)
        }
        Err(e) => {
            warnings.push(format!("could not fetch subject metadata: {e}"));
            (None, None, None)
        }
    };

    let stars = rating_val
        .get("stats")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_f64()).collect())
        .unwrap_or_default();

    let type_ranks = rating_val
        .get("type_ranks")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let genre = opt_non_empty_str(item.get("type"))?;
                    let percentile = item.get("rank").and_then(|v| v.as_f64())?;
                    Some(TypeRank { genre, percentile })
                })
                .collect()
        })
        .unwrap_or_default();

    let summary = RatingSummary {
        id,
        kind: SubjectKind::Movie,
        title,
        value,
        count,
        wish_count: rating_val.get("wish_count").and_then(|v| v.as_u64()),
        doing_count: rating_val.get("doing_count").and_then(|v| v.as_u64()),
        done_count: rating_val.get("done_count").and_then(|v| v.as_u64()),
        stars,
        type_ranks,
    };

    let mut env = ResponseEnvelope::ok(summary);
    env.partial = !warnings.is_empty();
    env.warnings = warnings;
    Ok(env)
}

pub async fn comments(
    client: &DoubanClient,
    id_or_url: &str,
    limit: usize,
    start: usize,
) -> Result<ResponseEnvelope<Vec<ShortComment>>> {
    let id = extract_subject_id(id_or_url)?;
    let val: Value = client
        .get_rexxar_json(
            &format!("movie/{id}/interests"),
            &[
                ("start", start.to_string()),
                ("count", limit.clamp(1, 50).to_string()),
            ],
            false,
        )
        .await?;

    let (items, total) = parse_short_comments(&val);
    let next = start + items.len();
    let mut env = ResponseEnvelope::ok(items);
    env.total = total;
    if let Some(t) = total
        && next < t
    {
        env.next_start = Some(next);
        env.limited = true;
    }
    Ok(env)
}

pub async fn reviews(
    client: &DoubanClient,
    id_or_url: &str,
    limit: usize,
    start: usize,
) -> Result<ResponseEnvelope<Vec<ReviewItem>>> {
    let id = extract_subject_id(id_or_url)?;
    let val: Value = client
        .get_rexxar_json(
            &format!("movie/{id}/reviews"),
            &[
                ("start", start.to_string()),
                ("count", limit.clamp(1, 50).to_string()),
            ],
            false,
        )
        .await?;

    let (items, total) = parse_reviews(&val, SubjectKind::Movie);
    let next = start + items.len();
    let mut env = ResponseEnvelope::ok(items);
    env.total = total;
    if let Some(t) = total
        && next < t
    {
        env.next_start = Some(next);
        env.limited = true;
    }
    Ok(env)
}
