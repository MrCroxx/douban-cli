use crate::api::helpers::*;
use crate::api::movie::subject_collection;
use crate::error::{DoubanError, Result};
use crate::http::DoubanClient;
use crate::models::{
    BookDetail, BookNote, ChartItem, RatingSummary, ResponseEnvelope, ReviewItem, SearchItem,
    ShortComment, SubjectKind, TypeRank,
};
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;

#[derive(Debug, Deserialize)]
struct SuggestBookItem {
    id: String,
    title: String,
    #[serde(default)]
    author_name: Option<String>,
    #[serde(default)]
    year: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    pic: Option<String>,
}

/// Resolve a book subject ID, Douban book URL, or ISBN-10/ISBN-13 into a numeric subject ID.
pub async fn resolve_book_id(client: &DoubanClient, id_or_isbn: &str) -> Result<String> {
    if let Some(isbn) = normalize_isbn(id_or_isbn) {
        let url = format!("{}/isbn/{isbn}/", client.book_base.trim_end_matches('/'));
        let (status, loc) = client.resolve_redirect(&url, false).await?;
        if let Some(location) = loc
            && let Ok(id) = extract_subject_id(&location)
        {
            return Ok(id);
        }
        return Err(DoubanError::Api {
            status,
            message: format!("could not resolve ISBN `{isbn}` to a Douban book subject"),
        });
    }
    extract_subject_id(id_or_isbn)
}

pub fn resolve_book_chart_slug(category: &str) -> Result<&'static str> {
    match category.trim().to_ascii_lowercase().as_str() {
        "" | "小说" | "虚构" | "虚构类" | "fiction" => Ok("book_fiction"),
        "非虚构" | "非虚构类" | "nonfiction" | "non-fiction" => Ok("book_nonfiction"),
        "畅销" | "畅销榜" | "bestseller" => Ok("book_bestseller"),
        "热门" | "hot" => Ok("book_hot"),
        "高分" | "score" => Ok("book_score"),
        "经典" | "classic" => Ok("book_classic"),
        "影视原著" | "film" => Ok("book_film_original"),
        "新书" | "latest" => Ok("book_latest"),
        other => Err(DoubanError::InvalidInput(format!(
            "unknown book chart category `{other}`; supported: 小说/虚构, 非虚构, 畅销, 热门, 高分, 经典, 影视原著, 新书"
        ))),
    }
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

    // Direct ISBN lookup if the query is an ISBN.
    if normalize_isbn(q).is_some()
        && let Ok(detail_env) = info(client, q).await
    {
        let b = detail_env.data;
        let item = SearchItem {
            id: b.id,
            title: b.title,
            subtitle: b.subtitle,
            year: b.pubdate.first().cloned(),
            kind: "book".into(),
            rating: b.rating,
            rating_count: b.rating_count,
            author: if b.authors.is_empty() {
                None
            } else {
                Some(b.authors.join(" / "))
            },
            url: b.url,
            cover_url: b.cover_url,
        };
        let mut env = ResponseEnvelope::ok(vec![item]);
        env.total = Some(1);
        return Ok(env);
    }

    let mut results = Vec::new();
    let mut seen = HashSet::new();
    let mut warnings = Vec::new();

    // Primary: `book.douban.com/j/subject_suggest` (strictly books, includes author + year)
    let suggest_url = format!(
        "{}/j/subject_suggest",
        client.book_base.trim_end_matches('/')
    );
    match client
        .get_desktop_json::<Vec<SuggestBookItem>>(
            &suggest_url,
            &format!("{}/", client.book_base.trim_end_matches('/')),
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
                    url: item
                        .url
                        .unwrap_or_else(|| format!("https://book.douban.com/subject/{}/", item.id)),
                    id: item.id,
                    title: item.title,
                    subtitle: None,
                    year: item.year.filter(|s| !s.trim().is_empty()),
                    kind: "book".into(),
                    rating: None,
                    rating_count: None,
                    author: item.author_name.filter(|s| !s.trim().is_empty()),
                    cover_url: item.pic,
                });
            }
        }
        Err(e) => warnings.push(format!("book suggest failed: {e}")),
    }

    // Supplement & enrich ratings via Rexxar search filtered to `target_type == "book"`.
    match client
        .get_rexxar_json::<Value>(
            "search",
            &[
                ("q", q.to_string()),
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
                    if entry.get("target_type").and_then(|v| v.as_str()) != Some("book") {
                        continue;
                    }
                    let Some(target) = entry.get("target") else {
                        continue;
                    };
                    let id = val_id_str(target.get("id").unwrap_or(&Value::Null));
                    if id.is_empty() {
                        continue;
                    }
                    let (rating, rating_count) = parse_rexxar_rating(target.get("rating"));
                    if let Some(existing) = results.iter_mut().find(|r| r.id == id) {
                        if existing.rating.is_none() {
                            existing.rating = rating;
                            existing.rating_count = rating_count;
                        }
                        if existing.subtitle.is_none() {
                            existing.subtitle = opt_non_empty_str(target.get("card_subtitle"));
                        }
                    } else if seen.insert(id.clone()) {
                        results.push(SearchItem {
                            title: opt_non_empty_str(target.get("title")).unwrap_or_default(),
                            subtitle: opt_non_empty_str(target.get("card_subtitle")),
                            year: opt_non_empty_str(target.get("year")),
                            kind: "book".into(),
                            rating,
                            rating_count,
                            author: None,
                            url: format!("https://book.douban.com/subject/{id}/"),
                            cover_url: opt_non_empty_str(target.get("cover_url")),
                            id,
                        });
                    }
                }
            }
        }
        Err(e) => warnings.push(format!("rexxar search enrichment failed: {e}")),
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

pub async fn info(client: &DoubanClient, id_or_isbn: &str) -> Result<ResponseEnvelope<BookDetail>> {
    let input_isbn = normalize_isbn(id_or_isbn);
    let id = resolve_book_id(client, id_or_isbn).await?;
    let with_auth = client.session().is_some();
    let val: Value = client
        .get_rexxar_json(&format!("book/{id}"), &[], with_auth)
        .await?;

    let (rating, rating_count) = parse_rexxar_rating(val.get("rating"));
    let title = opt_non_empty_str(val.get("title")).unwrap_or_default();
    let pubdate = parse_str_list(val.get("pubdate"));
    let year = pubdate
        .first()
        .and_then(|d| d.split('-').next())
        .map(ToString::to_string);
    let my_record = val.get("interest").and_then(|i| {
        parse_user_record_from_interest(i, &id, SubjectKind::Book, Some(title.clone()), year)
    });

    let detail = BookDetail {
        id: val_id_str(val.get("id").unwrap_or(&Value::String(id.clone()))),
        title,
        subtitle: opt_non_empty_str(val.get("book_subtitle"))
            .or_else(|| opt_non_empty_str(val.get("subtitle"))),
        authors: parse_str_list(val.get("author")),
        translators: parse_str_list(val.get("translator")),
        press: parse_str_list(val.get("press")),
        pubdate,
        pages: parse_str_list(val.get("pages")),
        price: parse_str_list(val.get("price")),
        isbn: opt_non_empty_str(val.get("isbn")).or(input_isbn),
        rating,
        rating_count,
        intro: opt_non_empty_str(val.get("intro")),
        author_intro: opt_non_empty_str(val.get("author_intro")),
        catalog: opt_non_empty_str(val.get("catalog")),
        comment_count: val.get("comment_count").and_then(|v| v.as_u64()),
        review_count: val.get("review_count").and_then(|v| v.as_u64()),
        annotation_count: val.get("annotation_count").and_then(|v| v.as_u64()),
        url: opt_non_empty_str(val.get("url"))
            .unwrap_or_else(|| format!("https://book.douban.com/subject/{id}/")),
        cover_url: opt_non_empty_str(val.get("cover_url"))
            .or_else(|| opt_non_empty_str(val.get("pic").and_then(|p| p.get("large")))),
        my_record,
    };

    Ok(ResponseEnvelope::ok(detail))
}

pub async fn top250(
    client: &DoubanClient,
    page: usize,
    limit: usize,
) -> Result<ResponseEnvelope<Vec<ChartItem>>> {
    let page = page.max(1);
    let count = limit.clamp(1, 50);
    let start = (page - 1) * count;
    subject_collection(client, "book_top250", start, count, SubjectKind::Book).await
}

pub async fn chart(
    client: &DoubanClient,
    category: &str,
    limit: usize,
    start: usize,
) -> Result<ResponseEnvelope<Vec<ChartItem>>> {
    let slug = resolve_book_chart_slug(category)?;
    subject_collection(client, slug, start, limit, SubjectKind::Book).await
}

pub async fn new_books(
    client: &DoubanClient,
    category: Option<&str>,
    limit: usize,
) -> Result<ResponseEnvelope<Vec<ChartItem>>> {
    let cat = category
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "全部");
    let Some(subcat) = cat else {
        return subject_collection(client, "book_latest", 0, limit, SubjectKind::Book).await;
    };

    let mut url = url::Url::parse(&format!(
        "{}/latest",
        client.book_base.trim_end_matches('/')
    ))
    .map_err(|e| DoubanError::Parse(e.to_string()))?;
    url.query_pairs_mut().append_pair("subcat", subcat);

    let html = client
        .get_desktop_html(
            url.as_str(),
            &format!("{}/latest", client.book_base.trim_end_matches('/')),
            false,
        )
        .await?;

    let mut items = parse_latest_books_html(&html);
    let total = Some(items.len());
    let limited = items.len() > limit;
    items.truncate(limit);

    let mut env = ResponseEnvelope::ok(items);
    env.total = total;
    env.limited = limited;
    Ok(env)
}

/// Parse `https://book.douban.com/latest?subcat=...` HTML list items.
pub fn parse_latest_books_html(html: &str) -> Vec<ChartItem> {
    let doc = Html::parse_document(html);
    let li_sel = Selector::parse("ul.chart-dashed-list li.media").expect("valid selector");
    let title_sel = Selector::parse("h2 a[href*='/subject/']").expect("valid selector");
    let meta_sel = Selector::parse("p.subject-abstract").expect("valid selector");
    let rating_sel = Selector::parse("span.font-small").expect("valid selector");

    let mut out = Vec::new();
    for (idx, li) in doc.select(&li_sel).enumerate() {
        let Some(a) = li.select(&title_sel).next() else {
            continue;
        };
        let href = a.value().attr("href").unwrap_or("");
        let Ok(id) = extract_subject_id(href) else {
            continue;
        };
        let title = a.text().collect::<String>().trim().to_string();
        if title.is_empty() {
            continue;
        }
        let subtitle = li
            .select(&meta_sel)
            .next()
            .map(|el| el.text().collect::<String>().trim().to_string())
            .filter(|s| !s.is_empty());
        let rating = li
            .select(&rating_sel)
            .next()
            .and_then(|el| el.text().collect::<String>().trim().parse::<f64>().ok())
            .filter(|v| *v > 0.0);

        out.push(ChartItem {
            rank: Some(idx + 1),
            id: id.clone(),
            title,
            year: None,
            rating,
            rating_count: None,
            subtitle,
            info: None,
            url: format!("https://book.douban.com/subject/{id}/"),
        });
    }
    out
}

pub async fn rating(
    client: &DoubanClient,
    id_or_isbn: &str,
) -> Result<ResponseEnvelope<RatingSummary>> {
    let id = resolve_book_id(client, id_or_isbn).await?;
    let rating_path = format!("book/{id}/rating");
    let detail_path = format!("book/{id}");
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
            warnings.push(format!("could not fetch book metadata: {e}"));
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
        kind: SubjectKind::Book,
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
    id_or_isbn: &str,
    limit: usize,
    start: usize,
) -> Result<ResponseEnvelope<Vec<ShortComment>>> {
    let id = resolve_book_id(client, id_or_isbn).await?;
    let val: Value = client
        .get_rexxar_json(
            &format!("book/{id}/interests"),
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
    id_or_isbn: &str,
    limit: usize,
    start: usize,
) -> Result<ResponseEnvelope<Vec<ReviewItem>>> {
    let id = resolve_book_id(client, id_or_isbn).await?;
    let val: Value = client
        .get_rexxar_json(
            &format!("book/{id}/reviews"),
            &[
                ("start", start.to_string()),
                ("count", limit.clamp(1, 50).to_string()),
            ],
            false,
        )
        .await?;
    let (items, total) = parse_reviews(&val, SubjectKind::Book);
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

pub async fn notes(
    client: &DoubanClient,
    id_or_isbn: &str,
    limit: usize,
    start: usize,
) -> Result<ResponseEnvelope<Vec<BookNote>>> {
    let id = resolve_book_id(client, id_or_isbn).await?;
    let val: Value = client
        .get_rexxar_json(
            &format!("book/{id}/annotations"),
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
    let items: Vec<BookNote> = val
        .get("annotations")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|item| {
                    let note_id = val_id_str(item.get("id").unwrap_or(&Value::Null));
                    BookNote {
                        title: opt_non_empty_str(item.get("title")),
                        chapter: opt_non_empty_str(item.get("chapter")),
                        page: item.get("page").and_then(|v| v.as_u64()).filter(|p| *p > 0),
                        author: opt_non_empty_str(item.get("author").and_then(|u| u.get("name")))
                            .unwrap_or_else(|| "匿名用户".into()),
                        summary: opt_non_empty_str(item.get("abstract")).unwrap_or_default(),
                        create_time: opt_non_empty_str(item.get("create_time")),
                        url: opt_non_empty_str(item.get("url")).unwrap_or_else(|| {
                            format!("https://book.douban.com/annotation/{note_id}/")
                        }),
                        id: note_id,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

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
