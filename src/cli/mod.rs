pub mod output;

use crate::api::book;
use crate::api::doulist::{DEFAULT_DOULIST_ALL_MAX, DoulistOptions, fetch_doulist};
use crate::api::edit::{record_edit, record_get, record_unmark};
use crate::api::movie;
use crate::api::records::{
    DEFAULT_RECORDS_ALL_MAX, RecordQueryOptions, compute_stats, fetch_records, resolve_target_user,
    write_records_csv,
};
use crate::auth;
use crate::cli::output::*;
use crate::error::{DoubanError, Result};
use crate::http::DoubanClient;
use crate::models::{DoctorReport, RecordPatch, RecordStatus, ResponseEnvelope, SubjectKind};
use crate::session::{
    ENV_DOUBAN_COOKIE, clear_session, config_dir, load_session, save_session, session_file_mode,
    session_file_path,
};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::fs::File;
use std::io::{self, Read};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Parser)]
#[command(
    name = "douban-cli",
    version,
    about = "Fast, headless-friendly Rust CLI for Douban movies, books, doulists, and personal records."
)]
pub struct Cli {
    /// Emit structured JSON output
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Authenticate on a headless server via terminal QR code (--qr, default) or cookie/code import (--import)
    Login(LoginArgs),

    /// Inspect or verify saved authentication state
    Auth {
        #[command(subcommand)]
        action: AuthSubcommand,
    },

    /// Remove saved credentials
    Logout,

    /// Inspect runtime paths and session file permissions (never reads secrets)
    Doctor,

    /// Search movies and TV shows
    Search {
        query: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },

    /// Fetch movie or TV show details by numeric ID or Douban URL
    Movie { id: String },

    /// Browse hot movies
    Hot {
        #[arg(long, default_value = "热门")]
        tag: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        start: usize,
    },

    /// Browse hot TV shows
    Tv {
        #[arg(long, default_value = "热门")]
        tag: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        start: usize,
    },

    /// Movie genre rankings (e.g. 科幻, 剧情, 悬疑, 喜剧, or numeric genre code)
    Rank {
        genre: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        start: usize,
    },

    /// Douban Movie Top 250
    Top250 {
        #[arg(long, default_value_t = 1)]
        page: usize,
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },

    /// Weekly acclaimed movies chart (一周口碑电影榜)
    Weekly {
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },

    /// Upcoming movies (即将上映)
    Coming {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },

    /// Movie rating summary and star distribution
    Rating { id: String },

    /// Movie short comments
    Comments {
        id: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        start: usize,
    },

    /// Movie long reviews
    Reviews {
        id: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        start: usize,
    },

    /// Book queries and shortcuts
    Book {
        #[command(subcommand)]
        action: BookSubcommand,
    },

    /// Read a Douban doulist (片单/书单) by ID or URL
    List {
        id_or_url: String,
        #[arg(long, default_value_t = 30)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        start: usize,
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = DEFAULT_DOULIST_ALL_MAX)]
        max_items: usize,
        #[arg(long, value_enum)]
        kind: Option<SubjectKind>,
        #[arg(long)]
        query: Option<String>,
    },

    /// Query personal or public user records (想看/在看/看过, 想读/在读/读过)
    Records(RecordListArgs),

    /// Compute statistics over user records
    Stats(RecordListArgs),

    /// Export user records as JSON or CSV
    Export {
        #[command(flatten)]
        query: RecordListArgs,
        #[arg(long, value_enum, default_value_t = ExportFormat::Json)]
        format: ExportFormat,
        #[arg(short, long)]
        output: Option<PathBuf>,
    },

    /// Read or safely edit a single personal record
    Record {
        #[command(subcommand)]
        action: RecordSubcommand,
    },

    /// Shortcut: mark a movie (or book via --kind book) with status wish|do|collect
    Mark {
        id: String,
        status: String,
        #[arg(long, value_enum, default_value_t = SubjectKind::Movie)]
        kind: SubjectKind,
        #[arg(long)]
        rating: Option<u8>,
        #[arg(long)]
        comment: Option<String>,
        #[arg(long)]
        tags: Vec<String>,
        #[arg(long)]
        private: bool,
        #[arg(long)]
        dry_run: bool,
    },

    /// Shortcut: set a 1-5 star rating on a movie (or book via --kind book)
    Rate {
        id: String,
        rating: u8,
        #[arg(long, value_enum, default_value_t = SubjectKind::Movie)]
        kind: SubjectKind,
        #[arg(long)]
        dry_run: bool,
    },

    /// Shortcut: set short comment on a movie (or book via --kind book)
    Comment {
        id: String,
        comment: String,
        #[arg(long, value_enum, default_value_t = SubjectKind::Movie)]
        kind: SubjectKind,
        #[arg(long)]
        dry_run: bool,
    },

    /// Shortcut: remove a personal mark/record
    Unmark {
        id: String,
        #[arg(long, value_enum, default_value_t = SubjectKind::Movie)]
        kind: SubjectKind,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Args)]
pub struct LoginArgs {
    /// Pure-HTTP QR code login rendered directly in the terminal (default; scan with Douban mobile app)
    #[arg(long)]
    pub qr: bool,

    /// Import cookies/code from `db1_...`, Copy-as-cURL, raw Cookie header, Cookie-Editor JSON, or cookies.txt (omit value or pass `-` to read stdin)
    #[arg(long, num_args = 0..=1, default_missing_value = "-")]
    pub import: Option<String>,

    /// Read auth code or cookies from a file path
    #[arg(long)]
    pub file: Option<PathBuf>,

    /// Timeout in seconds for QR login
    #[arg(long, default_value_t = 180)]
    pub timeout: u64,
}

#[derive(Debug, Subcommand)]
pub enum AuthSubcommand {
    /// Verify the saved session against Douban and display the logged-in user
    Status,
    /// Print the compact `db1_...` code of the currently saved session (for transferring to another server)
    ExportCode,
}

#[derive(Debug, Subcommand)]
pub enum BookSubcommand {
    /// Search books by title, author, or ISBN
    Search {
        query: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Fetch book details by subject ID, URL, or ISBN
    Info { id_or_isbn: String },
    /// Douban Book Top 250
    Top250 {
        #[arg(long, default_value_t = 1)]
        page: usize,
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
    /// Book charts (小说/虚构, 非虚构, 畅销, 热门, 高分, 经典, 影视原著)
    Chart {
        #[arg(default_value = "小说")]
        category: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        start: usize,
    },
    /// New books express (新书速递, optional category e.g. 科学新知, 文学, 小说)
    New {
        category: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Book rating summary and star distribution
    Rating { id_or_isbn: String },
    /// Book short comments
    Comments {
        id_or_isbn: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        start: usize,
    },
    /// Book long reviews
    Reviews {
        id_or_isbn: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        start: usize,
    },
    /// Book reading notes (读书笔记)
    Notes {
        id_or_isbn: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        start: usize,
    },
    /// Shortcut: mark a book with status wish|do|collect
    Mark {
        id_or_isbn: String,
        status: String,
        #[arg(long)]
        rating: Option<u8>,
        #[arg(long)]
        comment: Option<String>,
        #[arg(long)]
        tags: Vec<String>,
        #[arg(long)]
        private: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Shortcut: rate a book (1-5)
    Rate {
        id_or_isbn: String,
        rating: u8,
        #[arg(long)]
        dry_run: bool,
    },
    /// Shortcut: comment on a book
    Comment {
        id_or_isbn: String,
        comment: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Shortcut: unmark a book
    Unmark {
        id_or_isbn: String,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Args)]
pub struct RecordListArgs {
    /// Target user ID or UID; omit to query your own logged-in account
    #[arg(long)]
    pub user: Option<String>,

    #[arg(long, value_enum, default_value_t = SubjectKind::Movie)]
    pub kind: SubjectKind,

    /// Status filter: wish|do|collect|all (also accepts mark|doing|done)
    #[arg(long, default_value = "collect")]
    pub status: String,

    #[arg(long, default_value_t = 30)]
    pub limit: usize,

    #[arg(long, default_value_t = 0)]
    pub start: usize,

    #[arg(long)]
    pub all: bool,

    #[arg(long, default_value_t = DEFAULT_RECORDS_ALL_MAX)]
    pub max_items: usize,

    /// Filter records on or after YYYY-MM-DD
    #[arg(long)]
    pub from: Option<String>,

    /// Filter records on or before YYYY-MM-DD
    #[arg(long)]
    pub to: Option<String>,

    /// Minimum user star rating (1..=5)
    #[arg(long)]
    pub min_rating: Option<u8>,

    /// Maximum user star rating (1..=5)
    #[arg(long)]
    pub max_rating: Option<u8>,

    /// Filter by keyword in title, comment, tags, or subject ID
    #[arg(long)]
    pub query: Option<String>,

    /// Filter by exact tag
    #[arg(long)]
    pub tag: Option<String>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ExportFormat {
    Json,
    Csv,
}

#[derive(Debug, Subcommand)]
pub enum RecordSubcommand {
    /// Fetch your current record for a subject
    Get {
        id: String,
        #[arg(long, value_enum, default_value_t = SubjectKind::Movie)]
        kind: SubjectKind,
    },
    /// Safely edit your record (unspecified fields are preserved)
    Edit {
        id: String,
        #[arg(long, value_enum, default_value_t = SubjectKind::Movie)]
        kind: SubjectKind,
        /// Record status: wish|do|collect
        #[arg(long)]
        status: Option<String>,
        /// Star rating 1..=5
        #[arg(long)]
        rating: Option<u8>,
        /// Clear existing star rating
        #[arg(long)]
        clear_rating: bool,
        /// Short comment text
        #[arg(long)]
        comment: Option<String>,
        /// Clear existing comment
        #[arg(long)]
        clear_comment: bool,
        /// Tags (comma or space separated; repeatable)
        #[arg(long)]
        tags: Vec<String>,
        /// Clear existing tags
        #[arg(long)]
        clear_tags: bool,
        /// Make record private (仅自己可见)
        #[arg(long, conflicts_with = "public")]
        private: bool,
        /// Make record public
        #[arg(long, conflicts_with = "private")]
        public: bool,
        /// Preview the merged record without writing to Douban
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove (unmark) a personal record
    Unmark {
        id: String,
        #[arg(long, value_enum, default_value_t = SubjectKind::Movie)]
        kind: SubjectKind,
        #[arg(long)]
        dry_run: bool,
    },
}

fn parse_status_arg(raw: &str) -> Result<Option<RecordStatus>> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed == "all" {
        return Ok(None);
    }
    RecordStatus::parse(&trimmed).map(Some).ok_or_else(|| {
        DoubanError::InvalidInput(format!(
            "invalid status `{raw}`; expected wish, do, collect, or all"
        ))
    })
}

fn parse_required_status(raw: &str) -> Result<RecordStatus> {
    RecordStatus::parse(raw).ok_or_else(|| {
        DoubanError::InvalidInput(format!(
            "invalid status `{raw}`; expected wish, do, or collect"
        ))
    })
}

fn build_record_options(args: &RecordListArgs) -> Result<RecordQueryOptions> {
    Ok(RecordQueryOptions {
        user: args.user.clone(),
        kind: args.kind,
        status: parse_status_arg(&args.status)?,
        start: args.start,
        limit: args.limit,
        all: args.all,
        max_items: args.max_items,
        from_date: args.from.clone(),
        to_date: args.to.clone(),
        min_rating: args.min_rating,
        max_rating: args.max_rating,
        query: args.query.clone(),
        tag: args.tag.clone(),
    })
}

fn read_secret_input(inline: Option<&str>, file: Option<&PathBuf>, prompt: &str) -> Result<String> {
    if let Some(path) = file {
        return Ok(std::fs::read_to_string(path)?);
    }
    if let Some(val) = inline
        && val != "-"
    {
        return Ok(val.to_string());
    }
    eprintln!("{prompt}");
    let mut buf = String::new();
    io::stdin().read_to_string(&mut buf)?;
    Ok(buf)
}

pub async fn run(cli: Cli) -> Result<()> {
    let json = cli.json;

    match cli.command {
        Command::Doctor => {
            let cfg = config_dir();
            let sess_path = session_file_path();
            let exists = sess_path.exists();
            let report = DoctorReport {
                version: env!("CARGO_PKG_VERSION").to_string(),
                config_dir: cfg.display().to_string(),
                session_file: sess_path.display().to_string(),
                session_file_exists: exists,
                session_file_mode: if exists {
                    session_file_mode(&sess_path)
                } else {
                    None
                },
                env_cookie_present: std::env::var(ENV_DOUBAN_COOKIE)
                    .map(|v| !v.trim().is_empty())
                    .unwrap_or(false),
            };
            if json {
                print_json(&ResponseEnvelope::ok(report))?;
            } else {
                print_doctor(&report);
            }
            Ok(())
        }

        Command::Logout => {
            let removed = clear_session()?;
            if json {
                print_json(&ResponseEnvelope::ok(serde_json::json!({
                    "logged_out": true,
                    "session_file_removed": removed,
                })))?;
            } else if removed {
                println!("Logged out and removed saved session.");
            } else {
                println!("No saved session file found.");
            }
            Ok(())
        }

        Command::Login(args) => handle_login(args, json).await,

        Command::Auth { action } => handle_auth(action, json).await,

        other => {
            let session = load_session()?;
            let client = DoubanClient::new(session)?;
            dispatch_api_command(client, other, json).await
        }
    }
}

async fn handle_login(args: LoginArgs, json: bool) -> Result<()> {
    let has_import = args.import.is_some() || args.file.is_some();
    if args.qr && has_import {
        return Err(DoubanError::InvalidInput(
            "choose only one login mode: --qr or --import/--file".into(),
        ));
    }

    if has_import {
        let raw = read_secret_input(
            args.import.as_deref(),
            args.file.as_ref(),
            "Paste Copy-as-cURL, Cookie header, `db1_...` code, JSON, or cookies.txt, then press Ctrl+D:",
        )?;
        let (session, profile) = auth::login_via_input(&raw).await?;
        let path = save_session(&session)?;
        if json {
            print_json(&ResponseEnvelope::ok(serde_json::json!({
                "user": profile,
                "saved_path": path.display().to_string(),
            })))?;
        } else {
            println!("登录成功: {} ({})", profile.name, profile.uid);
            println!("会话已保存 (0600): {}", path.display());
        }
        return Ok(());
    }

    // Default mode (or explicit `--qr`): terminal QR code login!
    let (session, profile) = auth::login_via_qr(
        Duration::from_secs(args.timeout),
        |challenge| {
            eprintln!("请使用手机豆瓣 App 扫描下方二维码登录：\n");
            eprint!("{}", challenge.terminal_qr);
            if let Some(ref img) = challenge.img_url {
                eprintln!("\n二维码图片地址:\n{img}");
            }
            eprintln!("等待扫码确认...");
        },
        |msg| eprintln!("[auth] {msg}"),
    )
    .await?;

    let path = save_session(&session)?;
    if json {
        print_json(&ResponseEnvelope::ok(serde_json::json!({
            "user": profile,
            "saved_path": path.display().to_string(),
        })))?;
    } else {
        println!("登录成功: {} ({})", profile.name, profile.uid);
        println!("会话已保存 (0600): {}", path.display());
    }
    Ok(())
}

async fn handle_auth(action: AuthSubcommand, json: bool) -> Result<()> {
    let Some(session) = load_session()? else {
        return Err(DoubanError::AuthRequired(
            "no saved session; run `douban-cli login --qr`, `douban-cli login --code`, or `douban-cli login --import`".into(),
        ));
    };

    match action {
        AuthSubcommand::Status => {
            let (enriched, profile) = auth::verify_and_enrich_session(session).await?;
            // Persist refreshed metadata (e.g. `ck` / `uid` / `name`) when using file storage.
            if std::env::var(ENV_DOUBAN_COOKIE).is_err() {
                let _ = save_session(&enriched);
            }
            if json {
                print_json(&ResponseEnvelope::ok(serde_json::json!({
                    "authenticated": true,
                    "has_ck": enriched.ck.is_some(),
                    "user": profile,
                })))?;
            } else {
                println!(
                    "已登录: {} (uid: {}, id: {}, ck: {})",
                    profile.name,
                    profile.uid,
                    profile.id,
                    if enriched.ck.is_some() {
                        "ok"
                    } else {
                        "missing"
                    }
                );
                println!("主页: {}", profile.url);
            }
            Ok(())
        }
        AuthSubcommand::ExportCode => {
            let code = session.encode_auth_code()?;
            if json {
                print_json(&ResponseEnvelope::ok(serde_json::json!({
                    "auth_code": code
                })))?;
            } else {
                println!("{code}");
            }
            Ok(())
        }
    }
}

async fn dispatch_api_command(client: DoubanClient, cmd: Command, json: bool) -> Result<()> {
    match cmd {
        Command::Search { query, limit } => {
            let env = movie::search(&client, &query, limit).await?;
            if json {
                print_json(&env)?;
            } else {
                print_search_items(&env);
            }
        }
        Command::Movie { id } => {
            let env = movie::detail(&client, &id).await?;
            if json {
                print_json(&env)?;
            } else {
                print_movie_detail(&env);
            }
        }
        Command::Hot { tag, limit, start } => {
            let env = movie::hot_or_tv(&client, false, &tag, limit, start).await?;
            if json {
                print_json(&env)?;
            } else {
                print_chart_items(&env);
            }
        }
        Command::Tv { tag, limit, start } => {
            let env = movie::hot_or_tv(&client, true, &tag, limit, start).await?;
            if json {
                print_json(&env)?;
            } else {
                print_chart_items(&env);
            }
        }
        Command::Rank {
            genre,
            limit,
            start,
        } => {
            let env = movie::rank_by_genre(&client, &genre, limit, start).await?;
            if json {
                print_json(&env)?;
            } else {
                print_chart_items(&env);
            }
        }
        Command::Top250 { page, limit } => {
            let env = movie::top250(&client, page, limit).await?;
            if json {
                print_json(&env)?;
            } else {
                print_chart_items(&env);
            }
        }
        Command::Weekly { limit } => {
            let env = movie::weekly(&client, limit).await?;
            if json {
                print_json(&env)?;
            } else {
                print_chart_items(&env);
            }
        }
        Command::Coming { limit } => {
            let env = movie::coming(&client, limit).await?;
            if json {
                print_json(&env)?;
            } else {
                print_chart_items(&env);
            }
        }
        Command::Rating { id } => {
            let env = movie::rating(&client, &id).await?;
            if json {
                print_json(&env)?;
            } else {
                print_rating_summary(&env);
            }
        }
        Command::Comments { id, limit, start } => {
            let env = movie::comments(&client, &id, limit, start).await?;
            if json {
                print_json(&env)?;
            } else {
                print_comments(&env);
            }
        }
        Command::Reviews { id, limit, start } => {
            let env = movie::reviews(&client, &id, limit, start).await?;
            if json {
                print_json(&env)?;
            } else {
                print_reviews(&env);
            }
        }
        Command::Book { action } => {
            dispatch_book_command(&client, action, json).await?;
        }
        Command::List {
            id_or_url,
            limit,
            start,
            all,
            max_items,
            kind,
            query,
        } => {
            let opts = DoulistOptions {
                start,
                limit,
                all,
                max_items,
                kind,
                query,
            };
            let env = fetch_doulist(&client, &id_or_url, &opts).await?;
            if json {
                print_json(&env)?;
            } else {
                print_doulist(&env);
            }
        }
        Command::Records(args) => {
            let opts = build_record_options(&args)?;
            let env = fetch_records(&client, &opts).await?;
            if json {
                print_json(&env)?;
            } else {
                print_records(&env);
            }
        }
        Command::Stats(args) => {
            let opts = build_record_options(&args)?;
            let (target_user, _) = resolve_target_user(&client, opts.user.as_deref())?;
            let rec_env = fetch_records(&client, &opts).await?;
            let stats = compute_stats(&target_user, opts.kind, opts.status, &rec_env.data);
            let mut env = ResponseEnvelope::ok(stats);
            env.partial = rec_env.partial;
            env.warnings = rec_env.warnings;
            env.limited = rec_env.limited;
            env.total = rec_env.total;
            env.next_start = rec_env.next_start;
            if json {
                print_json(&env)?;
            } else {
                print_stats(&env);
            }
        }
        Command::Export {
            query,
            format,
            output,
        } => {
            let opts = build_record_options(&query)?;
            let rec_env = fetch_records(&client, &opts).await?;
            match (format, output) {
                (ExportFormat::Json, Some(path)) => {
                    let f = File::create(&path)?;
                    serde_json::to_writer_pretty(f, &rec_env)?;
                    eprintln!(
                        "Exported {} records (JSON) to {}",
                        rec_env.data.len(),
                        path.display()
                    );
                }
                (ExportFormat::Json, None) => {
                    print_json(&rec_env)?;
                }
                (ExportFormat::Csv, Some(path)) => {
                    let f = File::create(&path)?;
                    write_records_csv(&rec_env.data, f)?;
                    eprintln!(
                        "Exported {} records (CSV) to {}",
                        rec_env.data.len(),
                        path.display()
                    );
                }
                (ExportFormat::Csv, None) => {
                    write_records_csv(&rec_env.data, io::stdout())?;
                }
            }
            print_envelope_warnings(&rec_env);
        }
        Command::Record { action } => match action {
            RecordSubcommand::Get { id, kind } => {
                let env = record_get(&client, &id, kind).await?;
                if json {
                    print_json(&env)?;
                } else {
                    print_record_single(&env);
                }
            }
            RecordSubcommand::Edit {
                id,
                kind,
                status,
                rating,
                clear_rating,
                comment,
                clear_comment,
                tags,
                clear_tags,
                private,
                public,
                dry_run,
            } => {
                let patch = RecordPatch {
                    status: match status {
                        Some(s) => Some(parse_required_status(&s)?),
                        None => None,
                    },
                    rating,
                    clear_rating,
                    comment,
                    clear_comment,
                    tags: if tags.is_empty() { None } else { Some(tags) },
                    clear_tags,
                    is_private: if private {
                        Some(true)
                    } else if public {
                        Some(false)
                    } else {
                        None
                    },
                };
                let env = record_edit(&client, &id, kind, &patch, dry_run).await?;
                if json {
                    print_json(&env)?;
                } else {
                    print_record_edit(&env);
                }
            }
            RecordSubcommand::Unmark { id, kind, dry_run } => {
                let env = record_unmark(&client, &id, kind, dry_run).await?;
                if json {
                    print_json(&env)?;
                } else {
                    println!("{}", serde_json::to_string_pretty(&env.data)?);
                }
            }
        },
        Command::Mark {
            id,
            status,
            kind,
            rating,
            comment,
            tags,
            private,
            dry_run,
        } => {
            let patch = RecordPatch {
                status: Some(parse_required_status(&status)?),
                rating,
                clear_rating: false,
                comment,
                clear_comment: false,
                tags: if tags.is_empty() { None } else { Some(tags) },
                clear_tags: false,
                is_private: if private { Some(true) } else { None },
            };
            let env = record_edit(&client, &id, kind, &patch, dry_run).await?;
            if json {
                print_json(&env)?;
            } else {
                print_record_edit(&env);
            }
        }
        Command::Rate {
            id,
            rating,
            kind,
            dry_run,
        } => {
            let patch = RecordPatch {
                status: None,
                rating: Some(rating),
                clear_rating: false,
                comment: None,
                clear_comment: false,
                tags: None,
                clear_tags: false,
                is_private: None,
            };
            let env = record_edit(&client, &id, kind, &patch, dry_run).await?;
            if json {
                print_json(&env)?;
            } else {
                print_record_edit(&env);
            }
        }
        Command::Comment {
            id,
            comment,
            kind,
            dry_run,
        } => {
            let patch = RecordPatch {
                status: None,
                rating: None,
                clear_rating: false,
                comment: Some(comment),
                clear_comment: false,
                tags: None,
                clear_tags: false,
                is_private: None,
            };
            let env = record_edit(&client, &id, kind, &patch, dry_run).await?;
            if json {
                print_json(&env)?;
            } else {
                print_record_edit(&env);
            }
        }
        Command::Unmark { id, kind, dry_run } => {
            let env = record_unmark(&client, &id, kind, dry_run).await?;
            if json {
                print_json(&env)?;
            } else {
                println!("{}", serde_json::to_string_pretty(&env.data)?);
            }
        }
        Command::Login(_) | Command::Auth { .. } | Command::Logout | Command::Doctor => {
            unreachable!("handled before client creation")
        }
    }
    Ok(())
}

async fn dispatch_book_command(
    client: &DoubanClient,
    action: BookSubcommand,
    json: bool,
) -> Result<()> {
    match action {
        BookSubcommand::Search { query, limit } => {
            let env = book::search(client, &query, limit).await?;
            if json {
                print_json(&env)?;
            } else {
                print_search_items(&env);
            }
        }
        BookSubcommand::Info { id_or_isbn } => {
            let env = book::info(client, &id_or_isbn).await?;
            if json {
                print_json(&env)?;
            } else {
                print_book_detail(&env);
            }
        }
        BookSubcommand::Top250 { page, limit } => {
            let env = book::top250(client, page, limit).await?;
            if json {
                print_json(&env)?;
            } else {
                print_chart_items(&env);
            }
        }
        BookSubcommand::Chart {
            category,
            limit,
            start,
        } => {
            let env = book::chart(client, &category, limit, start).await?;
            if json {
                print_json(&env)?;
            } else {
                print_chart_items(&env);
            }
        }
        BookSubcommand::New { category, limit } => {
            let env = book::new_books(client, category.as_deref(), limit).await?;
            if json {
                print_json(&env)?;
            } else {
                print_chart_items(&env);
            }
        }
        BookSubcommand::Rating { id_or_isbn } => {
            let env = book::rating(client, &id_or_isbn).await?;
            if json {
                print_json(&env)?;
            } else {
                print_rating_summary(&env);
            }
        }
        BookSubcommand::Comments {
            id_or_isbn,
            limit,
            start,
        } => {
            let env = book::comments(client, &id_or_isbn, limit, start).await?;
            if json {
                print_json(&env)?;
            } else {
                print_comments(&env);
            }
        }
        BookSubcommand::Reviews {
            id_or_isbn,
            limit,
            start,
        } => {
            let env = book::reviews(client, &id_or_isbn, limit, start).await?;
            if json {
                print_json(&env)?;
            } else {
                print_reviews(&env);
            }
        }
        BookSubcommand::Notes {
            id_or_isbn,
            limit,
            start,
        } => {
            let env = book::notes(client, &id_or_isbn, limit, start).await?;
            if json {
                print_json(&env)?;
            } else {
                print_book_notes(&env);
            }
        }
        BookSubcommand::Mark {
            id_or_isbn,
            status,
            rating,
            comment,
            tags,
            private,
            dry_run,
        } => {
            let patch = RecordPatch {
                status: Some(parse_required_status(&status)?),
                rating,
                clear_rating: false,
                comment,
                clear_comment: false,
                tags: if tags.is_empty() { None } else { Some(tags) },
                clear_tags: false,
                is_private: if private { Some(true) } else { None },
            };
            let env = record_edit(client, &id_or_isbn, SubjectKind::Book, &patch, dry_run).await?;
            if json {
                print_json(&env)?;
            } else {
                print_record_edit(&env);
            }
        }
        BookSubcommand::Rate {
            id_or_isbn,
            rating,
            dry_run,
        } => {
            let patch = RecordPatch {
                status: None,
                rating: Some(rating),
                clear_rating: false,
                comment: None,
                clear_comment: false,
                tags: None,
                clear_tags: false,
                is_private: None,
            };
            let env = record_edit(client, &id_or_isbn, SubjectKind::Book, &patch, dry_run).await?;
            if json {
                print_json(&env)?;
            } else {
                print_record_edit(&env);
            }
        }
        BookSubcommand::Comment {
            id_or_isbn,
            comment,
            dry_run,
        } => {
            let patch = RecordPatch {
                status: None,
                rating: None,
                clear_rating: false,
                comment: Some(comment),
                clear_comment: false,
                tags: None,
                clear_tags: false,
                is_private: None,
            };
            let env = record_edit(client, &id_or_isbn, SubjectKind::Book, &patch, dry_run).await?;
            if json {
                print_json(&env)?;
            } else {
                print_record_edit(&env);
            }
        }
        BookSubcommand::Unmark {
            id_or_isbn,
            dry_run,
        } => {
            let env = record_unmark(client, &id_or_isbn, SubjectKind::Book, dry_run).await?;
            if json {
                print_json(&env)?;
            } else {
                println!("{}", serde_json::to_string_pretty(&env.data)?);
            }
        }
    }
    Ok(())
}
