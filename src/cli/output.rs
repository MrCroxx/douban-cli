use crate::error::Result;
use crate::models::*;
use serde::Serialize;

pub fn print_json<T: Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

pub fn print_envelope_warnings<T>(env: &ResponseEnvelope<T>) {
    for w in &env.warnings {
        eprintln!("[warning] {w}");
    }
    if env.limited
        && let Some(next) = env.next_start
    {
        eprintln!("[info] more results available; resume with --start {next}");
    }
}

fn fmt_rating(r: Option<f64>) -> String {
    r.map(|v| format!("{v:.1}")).unwrap_or_else(|| "-".into())
}

fn fmt_stars(r: Option<u8>) -> String {
    match r {
        Some(n) if (1..=5).contains(&n) => "★".repeat(n as usize) + &"☆".repeat(5 - n as usize),
        _ => "-".into(),
    }
}

pub fn print_search_items(env: &ResponseEnvelope<Vec<SearchItem>>) {
    if env.data.is_empty() {
        println!("No results found.");
    } else {
        for item in &env.data {
            let year = item.year.as_deref().unwrap_or("-");
            let rating = fmt_rating(item.rating);
            println!(
                "[{}] {} ({})  评分:{}  id:{}",
                item.kind, item.title, year, rating, item.id
            );
            if let Some(ref author) = item.author {
                println!("    作者: {author}");
            }
            if let Some(ref sub) = item.subtitle {
                println!("    {sub}");
            }
        }
    }
    print_envelope_warnings(env);
}

pub fn print_chart_items(env: &ResponseEnvelope<Vec<ChartItem>>) {
    if env.data.is_empty() {
        println!("No items found.");
    } else {
        for item in &env.data {
            let rank = item
                .rank
                .map(|r| format!("{r:>3}."))
                .unwrap_or_else(|| "  - ".into());
            let year = item
                .year
                .as_deref()
                .map(|y| format!(" ({y})"))
                .unwrap_or_default();
            println!(
                "{rank} {}{}  评分:{}  id:{}",
                item.title,
                year,
                fmt_rating(item.rating),
                item.id
            );
            if let Some(ref sub) = item.subtitle {
                println!("      {sub}");
            }
        }
    }
    print_envelope_warnings(env);
}

pub fn print_movie_detail(env: &ResponseEnvelope<MovieDetail>) {
    let m = &env.data;
    println!(
        "{} ({})  [{}]",
        m.title,
        m.year.as_deref().unwrap_or("-"),
        m.id
    );
    if let Some(ref orig) = m.original_title
        && orig != &m.title
    {
        println!("原名: {orig}");
    }
    println!(
        "评分: {} ({} 人评价)",
        fmt_rating(m.rating),
        m.rating_count
            .map(|c| c.to_string())
            .unwrap_or_else(|| "-".into())
    );
    if !m.directors.is_empty() {
        println!("导演: {}", m.directors.join(" / "));
    }
    if !m.actors.is_empty() {
        let top: Vec<&str> = m.actors.iter().take(6).map(String::as_str).collect();
        println!("主演: {}", top.join(" / "));
    }
    if !m.genres.is_empty() {
        println!("类型: {}", m.genres.join(" / "));
    }
    if !m.countries.is_empty() {
        println!("地区: {}", m.countries.join(" / "));
    }
    if !m.pubdates.is_empty() {
        println!("上映: {}", m.pubdates.join(" / "));
    }
    if !m.durations.is_empty() {
        println!("片长: {}", m.durations.join(" / "));
    }
    if let Some(ep) = m.episodes_count {
        println!("集数: {ep}");
    }
    println!("链接: {}", m.url);
    if let Some(ref rec) = m.my_record {
        println!(
            "我的记录: {}  {}  {}",
            rec.status.zh_label(SubjectKind::Movie),
            fmt_stars(rec.rating),
            rec.comment.as_deref().unwrap_or("")
        );
    }
    if let Some(ref intro) = m.intro {
        println!("\n简介:\n{intro}");
    }
    print_envelope_warnings(env);
}

pub fn print_book_detail(env: &ResponseEnvelope<BookDetail>) {
    let b = &env.data;
    println!("{}  [{}]", b.title, b.id);
    if let Some(ref sub) = b.subtitle {
        println!("副标题: {sub}");
    }
    println!(
        "评分: {} ({} 人评价)",
        fmt_rating(b.rating),
        b.rating_count
            .map(|c| c.to_string())
            .unwrap_or_else(|| "-".into())
    );
    if !b.authors.is_empty() {
        println!("作者: {}", b.authors.join(" / "));
    }
    if !b.translators.is_empty() {
        println!("译者: {}", b.translators.join(" / "));
    }
    if !b.press.is_empty() {
        println!("出版社: {}", b.press.join(" / "));
    }
    if !b.pubdate.is_empty() {
        println!("出版年: {}", b.pubdate.join(" / "));
    }
    if !b.pages.is_empty() {
        println!("页数: {}", b.pages.join(" / "));
    }
    if !b.price.is_empty() {
        println!("定价: {}", b.price.join(" / "));
    }
    if let Some(ref isbn) = b.isbn {
        println!("ISBN: {isbn}");
    }
    println!("链接: {}", b.url);
    if let Some(ref rec) = b.my_record {
        println!(
            "我的记录: {}  {}  {}",
            rec.status.zh_label(SubjectKind::Book),
            fmt_stars(rec.rating),
            rec.comment.as_deref().unwrap_or("")
        );
    }
    if let Some(ref intro) = b.intro {
        println!("\n内容简介:\n{intro}");
    }
    print_envelope_warnings(env);
}

pub fn print_rating_summary(env: &ResponseEnvelope<RatingSummary>) {
    let r = &env.data;
    println!(
        "{} [{}]  评分: {} ({} 人评价)",
        r.title.as_deref().unwrap_or(&r.id),
        r.id,
        fmt_rating(r.value),
        r.count.map(|c| c.to_string()).unwrap_or_else(|| "-".into())
    );
    if !r.stars.is_empty() {
        for (i, pct) in r.stars.iter().enumerate().rev() {
            let star = i + 1;
            let bars = (pct * 30.0).round() as usize;
            println!("  {star}星 {:5.1}% {}", pct * 100.0, "█".repeat(bars));
        }
    }
    println!(
        "想看/读: {}  在看/读: {}  看过/读过: {}",
        r.wish_count
            .map(|c| c.to_string())
            .unwrap_or_else(|| "-".into()),
        r.doing_count
            .map(|c| c.to_string())
            .unwrap_or_else(|| "-".into()),
        r.done_count
            .map(|c| c.to_string())
            .unwrap_or_else(|| "-".into()),
    );
    for tr in &r.type_ranks {
        println!("  好于 {:.0}% 的{}", tr.percentile * 100.0, tr.genre);
    }
    print_envelope_warnings(env);
}

pub fn print_comments(env: &ResponseEnvelope<Vec<ShortComment>>) {
    if env.data.is_empty() {
        println!("No comments found.");
    } else {
        for c in &env.data {
            println!(
                "{}  {}  {}  👍{}",
                c.author,
                fmt_stars(c.rating),
                c.create_time.as_deref().unwrap_or(""),
                c.vote_count.unwrap_or(0)
            );
            println!("  {}\n", c.comment);
        }
    }
    print_envelope_warnings(env);
}

fn preview_text(s: &str, max_chars: usize) -> String {
    let cleaned = s.replace(['\r', '\n'], " ");
    let collapsed: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let head: String = collapsed.chars().take(max_chars).collect();
        format!("{head}...")
    }
}

pub fn print_reviews(env: &ResponseEnvelope<Vec<ReviewItem>>) {
    if env.data.is_empty() {
        println!("No reviews found.");
    } else {
        for r in &env.data {
            println!("{}  ({})  {}", r.title, r.author, fmt_stars(r.rating));
            println!("  {}", preview_text(&r.summary, 200));
            println!("  {}\n", r.url);
        }
    }
    print_envelope_warnings(env);
}

pub fn print_book_notes(env: &ResponseEnvelope<Vec<BookNote>>) {
    if env.data.is_empty() {
        println!("No reading notes found.");
    } else {
        for n in &env.data {
            let loc = match (n.chapter.as_deref(), n.page) {
                (Some(ch), Some(p)) => format!("{ch} (P{p})"),
                (Some(ch), None) => ch.to_string(),
                (None, Some(p)) => format!("P{p}"),
                (None, None) => String::new(),
            };
            println!(
                "{}  {}  {}",
                n.title.as_deref().unwrap_or("读书笔记"),
                n.author,
                loc
            );
            println!("  {}", preview_text(&n.summary, 200));
            println!("  {}\n", n.url);
        }
    }
    print_envelope_warnings(env);
}

pub fn print_doulist(env: &ResponseEnvelope<DoulistResult>) {
    let m = &env.data.meta;
    println!(
        "豆列: {} [{}]  创建者: {}  条目数: {}",
        m.title,
        m.id,
        m.owner.as_deref().unwrap_or("-"),
        m.items_count
            .map(|c| c.to_string())
            .unwrap_or_else(|| "-".into())
    );
    println!("链接: {}\n", m.url);
    for (idx, item) in env.data.items.iter().enumerate() {
        println!(
            "{:>3}. [{}] {}  评分:{}  id:{}",
            idx + 1,
            item.kind,
            item.title,
            fmt_rating(item.rating),
            item.subject_id
        );
        if let Some(ref sub) = item.subtitle {
            println!("      {sub}");
        }
        if let Some(ref c) = item.comment {
            println!("      评语: {c}");
        }
    }
    print_envelope_warnings(env);
}

pub fn print_records(env: &ResponseEnvelope<Vec<UserRecord>>) {
    if env.data.is_empty() {
        println!("No records found.");
    } else {
        for r in &env.data {
            let date = r
                .create_time
                .as_deref()
                .and_then(|d| d.get(..10))
                .unwrap_or("-");
            let priv_mark = if r.is_private {
                " [仅自己可见]"
            } else {
                ""
            };
            println!(
                "[{}] {}  {}  {}  id:{}{}",
                date,
                r.status.zh_label(r.kind),
                r.title.as_deref().unwrap_or(&r.subject_id),
                fmt_stars(r.rating),
                r.subject_id,
                priv_mark
            );
            if !r.tags.is_empty() {
                println!("    标签: {}", r.tags.join(" "));
            }
            if let Some(ref c) = r.comment {
                println!("    短评: {c}");
            }
        }
    }
    print_envelope_warnings(env);
}

pub fn print_record_single(env: &ResponseEnvelope<Option<UserRecord>>) {
    match &env.data {
        Some(r) => {
            println!(
                "{} [{}]  ({})",
                r.title.as_deref().unwrap_or(&r.subject_id),
                r.subject_id,
                r.kind
            );
            println!("状态: {}", r.status.zh_label(r.kind));
            println!("评分: {}", fmt_stars(r.rating));
            println!("短评: {}", r.comment.as_deref().unwrap_or("-"));
            println!(
                "标签: {}",
                if r.tags.is_empty() {
                    "-".into()
                } else {
                    r.tags.join(" ")
                }
            );
            println!("仅自己可见: {}", if r.is_private { "是" } else { "否" });
            if let Some(ref t) = r.create_time {
                println!("标记时间: {t}");
            }
        }
        None => println!("No record found for this subject."),
    }
}

pub fn print_record_edit(env: &ResponseEnvelope<RecordEditResult>) {
    let r = &env.data;
    if r.dry_run {
        println!("[DRY RUN] Preview changes for {} {}:", r.kind, r.subject_id);
    } else {
        println!(
            "[APPLIED & VERIFIED] Updated record for {} {}:",
            r.kind, r.subject_id
        );
    }
    let p = &r.planned;
    println!("  状态: {}", p.status.zh_label(p.kind));
    println!("  评分: {}", fmt_stars(p.rating));
    println!("  短评: {}", p.comment.as_deref().unwrap_or("-"));
    println!(
        "  标签: {}",
        if p.tags.is_empty() {
            "-".into()
        } else {
            p.tags.join(" ")
        }
    );
    println!("  仅自己可见: {}", if p.is_private { "是" } else { "否" });
    if r.dry_run {
        println!("\nRe-run without `--dry-run` to commit.");
    }
}

pub fn print_stats(env: &ResponseEnvelope<RecordStats>) {
    let s = &env.data;
    println!(
        "用户 {} 的{}统计 (共 {} 条, 已评分 {} 条, 平均分 {})",
        s.user,
        if s.kind == SubjectKind::Movie {
            "观影"
        } else {
            "阅读"
        },
        s.total_fetched,
        s.rated_count,
        s.average_rating
            .map(|v| format!("{v:.2}"))
            .unwrap_or_else(|| "-".into())
    );
    println!("\n星级分布:");
    for star in (1..=5).rev() {
        let count = s.rating_distribution.get(&star).copied().unwrap_or(0);
        println!("  {star}星: {count}");
    }
    if !s.by_year.is_empty() {
        println!("\n按年份:");
        for (year, count) in s.by_year.iter().rev() {
            println!("  {year}: {count}");
        }
    }
    if !s.top_tags.is_empty() {
        println!("\n常用标签:");
        for (tag, count) in &s.top_tags {
            println!("  {tag}: {count}");
        }
    }
    print_envelope_warnings(env);
}

pub fn print_doctor(report: &DoctorReport) {
    println!("douban-cli {}", report.version);
    println!("配置目录: {}", report.config_dir);
    println!(
        "会话文件: {} ({})",
        report.session_file,
        if report.session_file_exists {
            format!(
                "exists, mode {}",
                report.session_file_mode.as_deref().unwrap_or("unknown")
            )
        } else {
            "not found".into()
        }
    );
    println!(
        "DOUBAN_COOKIE 环境变量: {}",
        if report.env_cookie_present {
            "set"
        } else {
            "unset"
        }
    );
}
