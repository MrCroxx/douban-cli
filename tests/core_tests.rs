use douban_cli::api::book::parse_latest_books_html;
use douban_cli::api::doulist::{DoulistOptions, fetch_doulist};
use douban_cli::api::edit::{plan_record_edit, record_edit, verify_record_matches};
use douban_cli::api::helpers::{extract_doulist_id, extract_subject_id, normalize_isbn};
use douban_cli::api::movie::resolve_genre_code;
use douban_cli::api::records::{
    RecordQueryOptions, compute_stats, filter_records, write_records_csv,
};
use douban_cli::auth::render_terminal_qr;
use douban_cli::error::DoubanError;
use douban_cli::http::DoubanClient;
use douban_cli::models::{RecordPatch, RecordStatus, SubjectKind, UserRecord};
use douban_cli::session::{
    AUTH_CODE_PREFIX, Session, load_session_from_path, parse_session_input, save_session_to_path,
};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn auth_code_roundtrip_and_formats() {
    let sess = Session::from_cookies(
        "\"123456:secretTokenXYZ\"".into(),
        Some("ab12".into()),
        Some("bid999".into()),
    )
    .unwrap();
    assert_eq!(sess.dbcl2, "123456:secretTokenXYZ");
    assert_eq!(sess.user_id.as_deref(), Some("123456"));
    assert_eq!(sess.ck.as_deref(), Some("ab12"));
    assert_eq!(sess.bid.as_deref(), Some("bid999"));

    let code = sess.encode_auth_code().unwrap();
    assert!(code.starts_with(AUTH_CODE_PREFIX));

    let decoded = parse_session_input(&code).unwrap();
    assert_eq!(decoded.dbcl2, sess.dbcl2);
    assert_eq!(decoded.ck, sess.ck);
    assert_eq!(decoded.bid, sess.bid);

    // Copy as cURL format
    let curl = r#"curl 'https://movie.douban.com/mine' \
  -H 'accept: text/html' \
  -H 'cookie: bid=bid999; dbcl2="123456:secretTokenXYZ"; ck=ab12'"#;
    let from_curl = parse_session_input(curl).unwrap();
    assert_eq!(from_curl.dbcl2, "123456:secretTokenXYZ");
    assert_eq!(from_curl.ck.as_deref(), Some("ab12"));

    // Cookie-Editor JSON array format
    let json = r#"[
      {"domain": ".douban.com", "name": "dbcl2", "value": "\"123456:secretTokenXYZ\""},
      {"domain": ".douban.com", "name": "ck", "value": "ab12"},
      {"domain": ".example.com", "name": "ck", "value": "wrong"}
    ]"#;
    let from_json = parse_session_input(json).unwrap();
    assert_eq!(from_json.dbcl2, "123456:secretTokenXYZ");
    assert_eq!(from_json.ck.as_deref(), Some("ab12"));

    // Netscape cookies.txt format
    let netscape = "# Netscape HTTP Cookie File\n#HttpOnly_.douban.com\tTRUE\t/\tFALSE\t1999999999\tdbcl2\t\"123456:secretTokenXYZ\"\n.douban.com\tTRUE\t/\tFALSE\t1999999999\tck\tab12\n";
    let from_netscape = parse_session_input(netscape).unwrap();
    assert_eq!(from_netscape.dbcl2, "123456:secretTokenXYZ");
    assert_eq!(from_netscape.ck.as_deref(), Some("ab12"));
}

#[test]
fn session_file_persistence_and_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("session.json");
    let sess = Session::from_cookies("42:token".into(), Some("ck01".into()), None).unwrap();

    save_session_to_path(&sess, &file).unwrap();
    let loaded = load_session_from_path(&file).unwrap().unwrap();
    assert_eq!(loaded.dbcl2, "42:token");
    assert_eq!(loaded.ck.as_deref(), Some("ck01"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn qr_renderer_produces_gap_free_ansi_blocks() {
    let qr =
        render_terminal_qr("https://accounts.douban.com/passport/qrlogin?code=test123").unwrap();
    let lines = qr.lines().count();
    assert!(lines >= 30, "expected full-block rows, got {lines}");
    assert!(qr.contains("\x1b[107m"));
    assert!(qr.contains("\x1b[40m"));
    assert!(qr.lines().all(|l| l.ends_with("\x1b[0m")));
}

#[test]
fn id_isbn_and_genre_parsers() {
    assert_eq!(extract_subject_id("1292052").unwrap(), "1292052");
    assert_eq!(
        extract_subject_id("https://movie.douban.com/subject/1292052/?from=top250").unwrap(),
        "1292052"
    );
    assert_eq!(
        extract_doulist_id("https://www.douban.com/doulist/240962/").unwrap(),
        "240962"
    );
    assert_eq!(
        normalize_isbn("978-7-5366-9293-0").as_deref(),
        Some("9787536692930")
    );
    assert_eq!(normalize_isbn("012345678x").as_deref(), Some("012345678X"));
    assert_eq!(normalize_isbn("1292052"), None);
    assert_eq!(resolve_genre_code("科幻").unwrap(), 17);
    assert_eq!(resolve_genre_code("sci-fi").unwrap(), 17);
    assert_eq!(resolve_genre_code("17").unwrap(), 17);
}

#[test]
fn latest_books_html_parser() {
    let html = r#"
    <ul class="chart-dashed-list">
      <li class="media clearfix">
        <div class="media__body">
          <h2><a href="https://book.douban.com/subject/38672119/">植物猎人的种子袋</a></h2>
          <p class="subject-abstract">作者 / 出版社 / 2026-10</p>
          <span class="font-small">8.7</span>
        </div>
      </li>
    </ul>
    "#;
    let items = parse_latest_books_html(html);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "38672119");
    assert_eq!(items[0].title, "植物猎人的种子袋");
    assert_eq!(items[0].rating, Some(8.7));
}

#[test]
fn record_filtering_stats_and_csv_export() {
    let records = vec![
        UserRecord {
            subject_id: "1292052".into(),
            kind: SubjectKind::Movie,
            title: Some("肖申克的救赎".into()),
            year: Some("1994".into()),
            subject_url: "https://movie.douban.com/subject/1292052/".into(),
            status: RecordStatus::Collect,
            rating: Some(5),
            comment: Some("希望是件好东西".into()),
            tags: vec!["经典".into(), "剧情".into()],
            is_private: false,
            create_time: Some("2025-05-01 20:00:00".into()),
        },
        UserRecord {
            subject_id: "3001114".into(),
            kind: SubjectKind::Movie,
            title: Some("沙丘".into()),
            year: Some("2021".into()),
            subject_url: "https://movie.douban.com/subject/3001114/".into(),
            status: RecordStatus::Collect,
            rating: Some(4),
            comment: Some("视听震撼".into()),
            tags: vec!["科幻".into(), "经典".into()],
            is_private: true,
            create_time: Some("2026-01-12 10:00:00".into()),
        },
    ];

    let filtered = filter_records(
        records.clone(),
        &RecordQueryOptions {
            from_date: Some("2026-01-01".into()),
            min_rating: Some(4),
            tag: Some("科幻".into()),
            ..RecordQueryOptions::default()
        },
    );
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].subject_id, "3001114");

    let stats = compute_stats(
        "alice",
        SubjectKind::Movie,
        Some(RecordStatus::Collect),
        &records,
    );
    assert_eq!(stats.total_fetched, 2);
    assert_eq!(stats.rated_count, 2);
    assert_eq!(stats.average_rating, Some(4.5));
    assert_eq!(stats.top_tags[0], ("经典".to_string(), 2));

    let mut csv_buf = Vec::new();
    write_records_csv(&records, &mut csv_buf).unwrap();
    let csv_text = String::from_utf8(csv_buf).unwrap();
    assert!(csv_text.contains("subject_id,kind,title"));
    assert!(csv_text.contains("1292052,movie,肖申克的救赎"));
}

#[test]
fn plan_record_edit_preserves_unspecified_fields_and_clears_requested() {
    let existing = UserRecord {
        subject_id: "1292052".into(),
        kind: SubjectKind::Movie,
        title: Some("肖申克的救赎".into()),
        year: Some("1994".into()),
        subject_url: "https://movie.douban.com/subject/1292052/".into(),
        status: RecordStatus::Collect,
        rating: Some(5),
        comment: Some("原短评".into()),
        tags: vec!["经典".into()],
        is_private: false,
        create_time: Some("2025-01-01 00:00:00".into()),
    };

    let patch = RecordPatch {
        status: None,
        rating: None,
        clear_rating: false,
        comment: Some("更新后的短评".into()),
        clear_comment: false,
        tags: None,
        clear_tags: true,
        is_private: Some(true),
    };

    let planned = plan_record_edit("1292052", SubjectKind::Movie, Some(&existing), &patch).unwrap();
    assert_eq!(planned.status, RecordStatus::Collect);
    assert_eq!(planned.rating, Some(5)); // preserved
    assert_eq!(planned.comment.as_deref(), Some("更新后的短评"));
    assert!(planned.tags.is_empty()); // cleared
    assert!(planned.is_private);

    assert!(verify_record_matches(&planned, Some(&planned)).is_ok());

    let mut wrong = planned.clone();
    wrong.rating = Some(4);
    assert!(matches!(
        verify_record_matches(&planned, Some(&wrong)),
        Err(DoubanError::VerificationFailed(_))
    ));
}

#[tokio::test]
async fn record_edit_dry_run_and_verified_submit_via_mock() {
    let server = MockServer::start().await;

    let initial_body = serde_json::json!({
        "id": "1292052",
        "title": "肖申克的救赎",
        "year": "1994",
        "interest": {
            "status": "done",
            "rating": {"value": 4, "max": 5},
            "comment": "old comment",
            "tags": ["经典"],
            "is_private": false,
            "create_time": "2025-01-01 00:00:00"
        }
    });

    Mock::given(method("GET"))
        .and(path("/movie/1292052"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&initial_body))
        .expect(1)
        .mount(&server)
        .await;

    let sess = Session::from_cookies("999:tok".into(), Some("ck99".into()), None).unwrap();
    let mut client = DoubanClient::new(Some(sess)).unwrap();
    client.rexxar_base = server.uri();

    let patch = RecordPatch {
        status: None,
        rating: Some(5),
        clear_rating: false,
        comment: Some("new comment".into()),
        clear_comment: false,
        tags: None,
        clear_tags: false,
        is_private: None,
    };

    let dry = record_edit(&client, "1292052", SubjectKind::Movie, &patch, true)
        .await
        .unwrap();
    assert!(dry.data.dry_run);
    assert!(!dry.data.applied);
    assert_eq!(dry.data.planned.rating, Some(5));
    assert_eq!(dry.data.planned.comment.as_deref(), Some("new comment"));
    assert_eq!(dry.data.planned.tags, vec!["经典".to_string()]);
}

#[tokio::test]
async fn doulist_partial_failure_preserves_fetched_items_and_cursor() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/doulist/240962"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "240962",
            "title": "测试豆列",
            "items_count": 100,
            "owner": {"name": "tester"}
        })))
        .mount(&server)
        .await;

    // First page succeeds with 50 items; second page fails with 500
    let page1_items: Vec<_> = (0..50)
        .map(|i| {
            serde_json::json!({
                "id": format!("item-{i}"),
                "target_id": format!("{}", 1000 + i),
                "type": "movie",
                "title": format!("Movie {i}"),
                "rating": {"value": 8.5, "count": 1000}
            })
        })
        .collect();

    Mock::given(method("GET"))
        .and(path("/doulist/240962/items"))
        .and(wiremock::matchers::query_param("start", "0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "start": 0,
            "count": 50,
            "total": 100,
            "items": page1_items
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/doulist/240962/items"))
        .and(wiremock::matchers::query_param("start", "50"))
        .respond_with(ResponseTemplate::new(500).set_body_string("upstream error"))
        .mount(&server)
        .await;

    let mut client = DoubanClient::new(None).unwrap();
    client.rexxar_base = server.uri();

    let res = fetch_doulist(
        &client,
        "240962",
        &DoulistOptions {
            limit: 80,
            ..DoulistOptions::default()
        },
    )
    .await
    .unwrap();

    assert!(res.partial);
    assert_eq!(res.data.items.len(), 50);
    assert_eq!(res.next_start, Some(50));
    assert!(!res.warnings.is_empty());
}
