use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Structured response envelope used for `--json` output and library consumers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponseEnvelope<T> {
    pub data: T,
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub limited: bool,
    pub next_start: Option<usize>,
    pub total: Option<usize>,
}

impl<T> ResponseEnvelope<T> {
    pub fn ok(data: T) -> Self {
        Self {
            data,
            partial: false,
            warnings: Vec::new(),
            limited: false,
            next_start: None,
            total: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum SubjectKind {
    Movie,
    Book,
}

impl SubjectKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            SubjectKind::Movie => "movie",
            SubjectKind::Book => "book",
        }
    }
}

impl fmt::Display for SubjectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Canonical Douban record status.
/// Accepts both web names (`wish`, `do`, `collect`) and Rexxar names (`mark`, `doing`, `done`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordStatus {
    Wish,
    Do,
    Collect,
}

impl RecordStatus {
    pub fn parse(input: &str) -> Option<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "wish" | "mark" => Some(Self::Wish),
            "do" | "doing" => Some(Self::Do),
            "collect" | "done" => Some(Self::Collect),
            _ => None,
        }
    }

    /// Name used by Douban web endpoints (`wish` / `do` / `collect`).
    pub fn web_name(&self) -> &'static str {
        match self {
            Self::Wish => "wish",
            Self::Do => "do",
            Self::Collect => "collect",
        }
    }

    /// Name used by Douban Rexxar API endpoints (`mark` / `doing` / `done`).
    pub fn rexxar_name(&self) -> &'static str {
        match self {
            Self::Wish => "mark",
            Self::Do => "doing",
            Self::Collect => "done",
        }
    }

    pub fn zh_label(&self, kind: SubjectKind) -> &'static str {
        match (kind, self) {
            (SubjectKind::Movie, Self::Wish) => "想看",
            (SubjectKind::Movie, Self::Do) => "在看",
            (SubjectKind::Movie, Self::Collect) => "看过",
            (SubjectKind::Book, Self::Wish) => "想读",
            (SubjectKind::Book, Self::Do) => "在读",
            (SubjectKind::Book, Self::Collect) => "读过",
        }
    }
}

impl fmt::Display for RecordStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.web_name())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchItem {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub year: Option<String>,
    pub kind: String,
    pub rating: Option<f64>,
    pub rating_count: Option<u64>,
    pub author: Option<String>,
    pub url: String,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MovieDetail {
    pub id: String,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<String>,
    pub subtype: String,
    pub is_tv: bool,
    pub rating: Option<f64>,
    pub rating_count: Option<u64>,
    pub directors: Vec<String>,
    pub actors: Vec<String>,
    pub genres: Vec<String>,
    pub countries: Vec<String>,
    pub languages: Vec<String>,
    pub pubdates: Vec<String>,
    pub durations: Vec<String>,
    pub episodes_count: Option<u32>,
    pub aka: Vec<String>,
    pub intro: Option<String>,
    pub comment_count: Option<u64>,
    pub review_count: Option<u64>,
    pub url: String,
    pub cover_url: Option<String>,
    pub my_record: Option<UserRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookDetail {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub authors: Vec<String>,
    pub translators: Vec<String>,
    pub press: Vec<String>,
    pub pubdate: Vec<String>,
    pub pages: Vec<String>,
    pub price: Vec<String>,
    pub isbn: Option<String>,
    pub rating: Option<f64>,
    pub rating_count: Option<u64>,
    pub intro: Option<String>,
    pub author_intro: Option<String>,
    pub catalog: Option<String>,
    pub comment_count: Option<u64>,
    pub review_count: Option<u64>,
    pub annotation_count: Option<u64>,
    pub url: String,
    pub cover_url: Option<String>,
    pub my_record: Option<UserRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChartItem {
    pub rank: Option<usize>,
    pub id: String,
    pub title: String,
    pub year: Option<String>,
    pub rating: Option<f64>,
    pub rating_count: Option<u64>,
    pub subtitle: Option<String>,
    pub info: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RatingSummary {
    pub id: String,
    pub kind: SubjectKind,
    pub title: Option<String>,
    pub value: Option<f64>,
    pub count: Option<u64>,
    pub wish_count: Option<u64>,
    pub doing_count: Option<u64>,
    pub done_count: Option<u64>,
    /// Percentage distribution from 1-star to 5-star (0.0..=1.0).
    pub stars: Vec<f64>,
    pub type_ranks: Vec<TypeRank>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypeRank {
    pub genre: String,
    pub percentile: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShortComment {
    pub id: String,
    pub author: String,
    pub author_uid: Option<String>,
    pub rating: Option<u8>,
    pub status: Option<String>,
    pub comment: String,
    pub vote_count: Option<u64>,
    pub create_time: Option<String>,
    pub ip_location: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewItem {
    pub id: String,
    pub title: String,
    pub author: String,
    pub rating: Option<u8>,
    pub summary: String,
    pub useful_count: Option<u64>,
    pub comments_count: Option<u64>,
    pub create_time: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookNote {
    pub id: String,
    pub title: Option<String>,
    pub chapter: Option<String>,
    pub page: Option<u64>,
    pub author: String,
    pub summary: String,
    pub create_time: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoulistMeta {
    pub id: String,
    pub title: String,
    pub owner: Option<String>,
    pub desc: Option<String>,
    pub category: Option<String>,
    pub items_count: Option<usize>,
    pub followers_count: Option<u64>,
    pub create_time: Option<String>,
    pub update_time: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoulistItem {
    pub item_id: String,
    pub subject_id: String,
    pub kind: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub rating: Option<f64>,
    pub rating_count: Option<u64>,
    pub comment: Option<String>,
    pub create_time: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoulistResult {
    pub meta: DoulistMeta,
    pub items: Vec<DoulistItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserRecord {
    pub subject_id: String,
    pub kind: SubjectKind,
    pub title: Option<String>,
    pub year: Option<String>,
    pub subject_url: String,
    pub status: RecordStatus,
    /// User star rating (1..=5), or `None` if unrated.
    pub rating: Option<u8>,
    pub comment: Option<String>,
    pub tags: Vec<String>,
    pub is_private: bool,
    pub create_time: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordStats {
    pub user: String,
    pub kind: SubjectKind,
    pub status: Option<RecordStatus>,
    pub total_fetched: usize,
    pub rated_count: usize,
    pub average_rating: Option<f64>,
    pub rating_distribution: BTreeMap<u8, usize>,
    pub by_year: BTreeMap<String, usize>,
    pub top_tags: Vec<(String, usize)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordPatch {
    pub status: Option<RecordStatus>,
    pub rating: Option<u8>,
    pub clear_rating: bool,
    pub comment: Option<String>,
    pub clear_comment: bool,
    pub tags: Option<Vec<String>>,
    pub clear_tags: bool,
    pub is_private: Option<bool>,
}

impl RecordPatch {
    pub fn has_changes(&self) -> bool {
        self.status.is_some()
            || self.rating.is_some()
            || self.clear_rating
            || self.comment.is_some()
            || self.clear_comment
            || self.tags.is_some()
            || self.clear_tags
            || self.is_private.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordEditResult {
    pub subject_id: String,
    pub kind: SubjectKind,
    pub dry_run: bool,
    pub applied: bool,
    pub verified: bool,
    pub before: Option<UserRecord>,
    pub planned: UserRecord,
    pub after: Option<UserRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserProfile {
    pub id: String,
    pub uid: String,
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorReport {
    pub version: String,
    pub config_dir: String,
    pub session_file: String,
    pub session_file_exists: bool,
    pub session_file_mode: Option<String>,
    pub env_cookie_present: bool,
}
