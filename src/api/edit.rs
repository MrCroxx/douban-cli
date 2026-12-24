use crate::api::book::resolve_book_id;
use crate::api::helpers::*;
use crate::error::{DoubanError, Result};
use crate::http::DoubanClient;
use crate::models::{
    RecordEditResult, RecordPatch, RecordStatus, ResponseEnvelope, SubjectKind, UserRecord,
};
use serde_json::Value;

async fn resolve_id(client: &DoubanClient, id_or_ref: &str, kind: SubjectKind) -> Result<String> {
    match kind {
        SubjectKind::Movie => extract_subject_id(id_or_ref),
        SubjectKind::Book => resolve_book_id(client, id_or_ref).await,
    }
}

/// Read the authenticated user's single record for a movie or book.
pub async fn record_get(
    client: &DoubanClient,
    id_or_ref: &str,
    kind: SubjectKind,
) -> Result<ResponseEnvelope<Option<UserRecord>>> {
    let _ = client.require_session()?;
    let id = resolve_id(client, id_or_ref, kind).await?;
    let rec = fetch_single_record(client, &id, kind).await?;
    Ok(ResponseEnvelope::ok(rec))
}

async fn fetch_single_record(
    client: &DoubanClient,
    id: &str,
    kind: SubjectKind,
) -> Result<Option<UserRecord>> {
    let val: Value = client
        .get_rexxar_json(&format!("{}/{id}", kind.as_str()), &[], true)
        .await?;
    let title = opt_non_empty_str(val.get("title"));
    let year = opt_non_empty_str(val.get("year")).or_else(|| {
        parse_str_list(val.get("pubdate"))
            .first()
            .and_then(|d| d.split('-').next())
            .map(ToString::to_string)
    });
    let record = val
        .get("interest")
        .and_then(|i| parse_user_record_from_interest(i, id, kind, title, year));
    Ok(record)
}

/// Pure function: merge `patch` into `before` while preserving all unspecified fields.
pub fn plan_record_edit(
    subject_id: &str,
    kind: SubjectKind,
    before: Option<&UserRecord>,
    patch: &RecordPatch,
) -> Result<UserRecord> {
    if !patch.has_changes() {
        return Err(DoubanError::InvalidInput(
            "no changes specified; provide at least one of --status, --rating, --comment, --tags, --private/--public, or --clear-*".into(),
        ));
    }
    if patch.rating.is_some() && patch.clear_rating {
        return Err(DoubanError::InvalidInput(
            "cannot specify both --rating and --clear-rating".into(),
        ));
    }
    if patch.comment.is_some() && patch.clear_comment {
        return Err(DoubanError::InvalidInput(
            "cannot specify both --comment and --clear-comment".into(),
        ));
    }
    if patch.tags.is_some() && patch.clear_tags {
        return Err(DoubanError::InvalidInput(
            "cannot specify both --tags and --clear-tags".into(),
        ));
    }
    if let Some(r) = patch.rating
        && !(1..=5).contains(&r)
    {
        return Err(DoubanError::InvalidInput(format!(
            "rating must be between 1 and 5, got {r}"
        )));
    }

    let status = match (patch.status, before) {
        (Some(s), _) => s,
        (None, Some(existing)) => existing.status,
        (None, None) => {
            if patch.rating.is_some() || patch.comment.is_some() || patch.tags.is_some() {
                RecordStatus::Collect
            } else {
                return Err(DoubanError::InvalidInput(
                    "record does not exist yet; specify --status (wish|do|collect)".into(),
                ));
            }
        }
    };

    let rating = if patch.clear_rating {
        None
    } else if patch.rating.is_some() {
        patch.rating
    } else {
        before.and_then(|b| b.rating)
    };

    if status == RecordStatus::Wish && rating.is_some() {
        return Err(DoubanError::InvalidInput(
            "Douban does not allow a star rating on `wish` records; use `--clear-rating` or change `--status` to `do`/`collect`".into(),
        ));
    }

    let comment = if patch.clear_comment {
        None
    } else if let Some(ref c) = patch.comment {
        let t = c.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    } else {
        before.and_then(|b| b.comment.clone())
    };

    let tags = if patch.clear_tags {
        Vec::new()
    } else if let Some(ref t) = patch.tags {
        normalize_tags(t)
    } else {
        before.map(|b| b.tags.clone()).unwrap_or_default()
    };

    let is_private = patch
        .is_private
        .unwrap_or_else(|| before.map(|b| b.is_private).unwrap_or(false));

    let subject_url = before
        .map(|b| b.subject_url.clone())
        .unwrap_or_else(|| match kind {
            SubjectKind::Movie => format!("https://movie.douban.com/subject/{subject_id}/"),
            SubjectKind::Book => format!("https://book.douban.com/subject/{subject_id}/"),
        });

    Ok(UserRecord {
        subject_id: subject_id.to_string(),
        kind,
        title: before.and_then(|b| b.title.clone()),
        year: before.and_then(|b| b.year.clone()),
        subject_url,
        status,
        rating,
        comment,
        tags,
        is_private,
        create_time: before.and_then(|b| b.create_time.clone()),
    })
}

pub fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in tags {
        for part in raw.split(|c: char| c == ',' || c == '，' || c.is_whitespace()) {
            let t = part.trim();
            if !t.is_empty() && !out.iter().any(|existing| existing == t) {
                out.push(t.to_string());
            }
        }
    }
    out
}

/// Compare the editable fields between two records (ignoring timestamps and subject metadata).
pub fn records_editable_fields_equal(a: &UserRecord, b: &UserRecord) -> bool {
    a.status == b.status
        && a.rating == b.rating
        && a.comment.as_deref().unwrap_or("").trim() == b.comment.as_deref().unwrap_or("").trim()
        && a.tags == b.tags
        && a.is_private == b.is_private
}

pub fn verify_record_matches(planned: &UserRecord, actual: Option<&UserRecord>) -> Result<()> {
    let Some(actual) = actual else {
        return Err(DoubanError::VerificationFailed(
            "record is missing after write".into(),
        ));
    };
    let mut diffs = Vec::new();
    if actual.status != planned.status {
        diffs.push(format!(
            "status expected `{}` got `{}`",
            planned.status, actual.status
        ));
    }
    if actual.rating != planned.rating {
        diffs.push(format!(
            "rating expected `{:?}` got `{:?}`",
            planned.rating, actual.rating
        ));
    }
    if actual.comment.as_deref().unwrap_or("").trim()
        != planned.comment.as_deref().unwrap_or("").trim()
    {
        diffs.push(format!(
            "comment expected `{:?}` got `{:?}`",
            planned.comment, actual.comment
        ));
    }
    if actual.tags != planned.tags {
        diffs.push(format!(
            "tags expected `{:?}` got `{:?}`",
            planned.tags, actual.tags
        ));
    }
    if actual.is_private != planned.is_private {
        diffs.push(format!(
            "is_private expected `{}` got `{}`",
            planned.is_private, actual.is_private
        ));
    }
    if diffs.is_empty() {
        Ok(())
    } else {
        Err(DoubanError::VerificationFailed(diffs.join("; ")))
    }
}

/// Safely edit a movie or book record:
/// 1. Read current state (`before`) and compute `planned`
/// 2. If `dry_run`, return preview immediately
/// 3. Re-read right before write and abort on concurrent modification
/// 4. Submit once (no broadcast, no blind retry)
/// 5. Re-read and verify status, rating, comment, tags, and privacy
pub async fn record_edit(
    client: &DoubanClient,
    id_or_ref: &str,
    kind: SubjectKind,
    patch: &RecordPatch,
    dry_run: bool,
) -> Result<ResponseEnvelope<RecordEditResult>> {
    let session = client.require_session()?;
    let id = resolve_id(client, id_or_ref, kind).await?;

    let before = fetch_single_record(client, &id, kind).await?;
    let planned = plan_record_edit(&id, kind, before.as_ref(), patch)?;

    if dry_run {
        return Ok(ResponseEnvelope::ok(RecordEditResult {
            subject_id: id,
            kind,
            dry_run: true,
            applied: false,
            verified: false,
            before,
            planned,
            after: None,
        }));
    }

    let ck = session.ck.as_deref().ok_or_else(|| {
        DoubanError::SessionInvalid(
            "session is missing CSRF token `ck`; run `douban-cli auth status` or re-login".into(),
        )
    })?;

    // Re-read before write to detect concurrent changes.
    let latest = fetch_single_record(client, &id, kind).await?;
    let conflict = match (&before, &latest) {
        (None, None) => false,
        (Some(a), Some(b)) => !records_editable_fields_equal(a, b),
        _ => true,
    };
    if conflict {
        return Err(DoubanError::WriteConflict(format!(
            "record for {} {} changed between preview and submit; aborting without writing",
            kind.as_str(),
            id
        )));
    }

    submit_interest_write(client, &id, kind, &planned, ck).await?;

    // Post-write verification read.
    let after = fetch_single_record(client, &id, kind).await?;
    verify_record_matches(&planned, after.as_ref())?;

    Ok(ResponseEnvelope::ok(RecordEditResult {
        subject_id: id,
        kind,
        dry_run: false,
        applied: true,
        verified: true,
        before,
        planned,
        after,
    }))
}

async fn submit_interest_write(
    client: &DoubanClient,
    id: &str,
    kind: SubjectKind,
    planned: &UserRecord,
    ck: &str,
) -> Result<()> {
    let tags_joined = planned.tags.join(" ");
    let comment_str = planned.comment.clone().unwrap_or_default();
    let rating_str = planned.rating.map(|r| r.to_string()).unwrap_or_default();

    // Primary: Rexxar mobile API (no broadcast: `sync_douban=0`).
    let mut form: Vec<(&str, String)> = vec![
        ("ck", ck.to_string()),
        ("comment", comment_str.clone()),
        ("tags", tags_joined.clone()),
        (
            "is_private",
            if planned.is_private { "1" } else { "0" }.to_string(),
        ),
        ("sync_douban", "0".to_string()),
    ];
    if !rating_str.is_empty() {
        form.push(("rating", rating_str.clone()));
    }

    let rexxar_path = format!("{}/{id}/{}", kind.as_str(), planned.status.rexxar_name());
    let referer_path = format!("{}/subject/{id}/", kind.as_str());

    match client
        .post_rexxar_form::<Value>(&rexxar_path, &referer_path, &form)
        .await
    {
        Ok(_) => return Ok(()),
        Err(DoubanError::Api { status, .. }) if status == 404 || status == 405 => {
            // Fall through to web form endpoint once if Rexxar endpoint is unavailable.
        }
        Err(e) => return Err(e),
    }

    // Fallback: desktop web form endpoint (omitting `share-shuo` so nothing is broadcast).
    let base = match kind {
        SubjectKind::Movie => client.movie_base.trim_end_matches('/'),
        SubjectKind::Book => client.book_base.trim_end_matches('/'),
    };
    let web_url = format!("{base}/j/subject/{id}/interest");
    let referer = format!("{base}/subject/{id}/");
    let mut web_form: Vec<(&str, String)> = vec![
        ("ck", ck.to_string()),
        ("interest", planned.status.web_name().to_string()),
        ("rating", rating_str),
        ("foldcollect", "U".to_string()),
        ("tags", tags_joined),
        ("comment", comment_str),
    ];
    if planned.is_private {
        web_form.push(("private", "on".to_string()));
    }

    let (status, body) = client
        .post_desktop_form(&web_url, &referer, base, &web_form)
        .await?;
    if !(200..300).contains(&status) {
        return Err(DoubanError::Api {
            status,
            message: body,
        });
    }
    Ok(())
}

/// Remove (unmark) a movie or book record, with optional `--dry-run` and post-write verification.
pub async fn record_unmark(
    client: &DoubanClient,
    id_or_ref: &str,
    kind: SubjectKind,
    dry_run: bool,
) -> Result<ResponseEnvelope<Value>> {
    let session = client.require_session()?;
    let id = resolve_id(client, id_or_ref, kind).await?;
    let before = fetch_single_record(client, &id, kind).await?;

    if dry_run {
        return Ok(ResponseEnvelope::ok(serde_json::json!({
            "subject_id": id,
            "kind": kind,
            "action": "unmark",
            "dry_run": true,
            "applied": false,
            "verified": false,
            "before": before,
        })));
    }

    if before.is_none() {
        return Ok(ResponseEnvelope::ok(serde_json::json!({
            "subject_id": id,
            "kind": kind,
            "action": "unmark",
            "dry_run": false,
            "applied": false,
            "verified": true,
            "before": null,
            "note": "record was already absent",
        })));
    }

    let ck = session.ck.as_deref().ok_or_else(|| {
        DoubanError::SessionInvalid(
            "session is missing CSRF token `ck`; run `douban-cli auth status` or re-login".into(),
        )
    })?;

    let rexxar_path = format!("{}/{id}/unmark", kind.as_str());
    let referer_path = format!("{}/subject/{id}/", kind.as_str());
    let _: Value = client
        .post_rexxar_form(&rexxar_path, &referer_path, &[("ck", ck.to_string())])
        .await?;

    let after = fetch_single_record(client, &id, kind).await?;
    if after.is_some() {
        return Err(DoubanError::VerificationFailed(format!(
            "record for {} {} still exists after unmark",
            kind.as_str(),
            id
        )));
    }

    Ok(ResponseEnvelope::ok(serde_json::json!({
        "subject_id": id,
        "kind": kind,
        "action": "unmark",
        "dry_run": false,
        "applied": true,
        "verified": true,
        "before": before,
        "after": null,
    })))
}
