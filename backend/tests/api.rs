mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{Harness, PASSWORD};
use http_body_util::BodyExt;
use samba_manager::parser::parse_line;
use samba_manager::store::{self, IngestState, Line};
use serde_json::{Value, json};
use tower::ServiceExt;

async fn send(h: &Harness, req: Request<Body>) -> (StatusCode, axum::http::HeaderMap, Value) {
    let res = h.router().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, body)
}

fn get(uri: &str, cookie: Option<&str>) -> Request<Body> {
    let mut b = Request::get(uri);
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    b.body(Body::empty()).unwrap()
}

fn post_json(uri: &str, body: Value, cookie: Option<&str>) -> Request<Body> {
    let mut b = Request::post(uri).header(header::CONTENT_TYPE, "application/json");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    b.body(Body::from(body.to_string())).unwrap()
}

async fn login(h: &Harness) -> String {
    let (status, headers, _) = send(
        h,
        post_json(
            "/api/auth/login",
            json!({"username": "admin", "password": PASSWORD}),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let set = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
    assert!(set.contains("HttpOnly") && set.contains("SameSite=Strict"));
    set.split(';').next().unwrap().to_owned()
}

/// Inserts events directly, as the follower would.
async fn insert(h: &Harness, lines: &[String]) -> Vec<store::Event> {
    let start: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(src_offset), 0) + 1 FROM events")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    let batch: Vec<Line> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| Line::Parsed {
            offset: start as u64 + i as u64,
            parsed: Box::new(parse_line(l).unwrap()),
            raw: l.clone(),
        })
        .collect();
    let state = IngestState {
        generation: 1,
        dev: 1,
        inode: 1,
        fingerprint: None,
        offset: 0,
    };
    store::commit_batch(&h.pool, &state, &batch).await.unwrap()
}

fn ev(i: usize, share: &str, path: &str) -> String {
    format!(
        "2026-12-05T10:00:00.{i:06}Z [SMB AUDIT] alice|10.0.0.5|pc-01|{share}|unlinkat|ok|{path}"
    )
}

#[tokio::test]
async fn data_routes_require_login() {
    let h = Harness::new().await;
    for uri in [
        "/api/events",
        "/api/facets",
        "/api/histogram",
        "/api/status",
        "/api/events/stream",
        "/api/auth/me",
    ] {
        let (status, _, body) = send(&h, get(uri, None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
        assert_eq!(body["error"], "unauthorized");
    }
    let (status, _, _) = send(&h, get("/api/events", Some("sm_session=nothex"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let res = h.router().oneshot(get("/healthz", None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn wrong_credentials_and_rate_limit() {
    let h = Harness::new().await;
    for _ in 0..5 {
        let (status, _, body) = send(
            &h,
            post_json(
                "/api/auth/login",
                json!({"username": "admin", "password": "nope"}),
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["error"], "bad_credentials");
    }
    // Even the right password is refused while blocked.
    let (status, headers, _) = send(
        &h,
        post_json(
            "/api/auth/login",
            json!({"username": "admin", "password": PASSWORD}),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(headers.contains_key(header::RETRY_AFTER));
}

#[tokio::test]
async fn wrong_username_is_refused() {
    let h = Harness::new().await;
    let (status, _, _) = send(
        &h,
        post_json(
            "/api/auth/login",
            json!({"username": "root", "password": PASSWORD}),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// I09: a cookie copied before logout no longer works after it.
#[tokio::test]
async fn logout_revokes_copied_cookie() {
    let h = Harness::new().await;
    let cookie = login(&h).await;
    let (status, _, body) = send(&h, get("/api/auth/me", Some(&cookie))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["username"], "admin");

    let (status, headers, _) =
        send(&h, post_json("/api/auth/logout", json!({}), Some(&cookie))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        headers[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );

    let (status, _, _) = send(&h, get("/api/events", Some(&cookie))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// Changing the password in the config invalidates existing sessions.
#[tokio::test]
async fn password_change_invalidates_sessions() {
    let h = Harness::new().await;
    let cookie = login(&h).await;
    let (dir, mut config) = h.stop().await;
    config.auth.password_hash =
        samba_manager::config::hash_password("another password 123").unwrap();
    let h = Harness::with(dir, config).await;
    let (status, _, _) = send(&h, get("/api/events", Some(&cookie))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// I05: a fresh install with no events works.
#[tokio::test]
async fn empty_database() {
    let h = Harness::new().await;
    let cookie = login(&h).await;
    let (status, _, body) = send(&h, get("/api/facets", Some(&cookie))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["share"], json!([]));
    assert_eq!(body["oldest_ts_us"], Value::Null);
    let (status, _, body) = send(&h, get("/api/events", Some(&cookie))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"items": [], "next_before_id": null}));
    let (status, _, body) = send(&h, get("/api/status", Some(&cookie))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["counts"]["events"], 0);
}

/// I07: page size is bounded.
#[tokio::test]
async fn limit_is_validated() {
    let h = Harness::new().await;
    let cookie = login(&h).await;
    for bad in ["-1", "0", "501", "abc"] {
        let (status, _, _) =
            send(&h, get(&format!("/api/events?limit={bad}"), Some(&cookie))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "limit={bad}");
    }
}

/// Paging through everything returns every event exactly once.
#[tokio::test]
async fn pagination_visits_each_event_once() {
    let h = Harness::new().await;
    let cookie = login(&h).await;
    let lines: Vec<String> = (0..250)
        .map(|i| ev(i, "data", &format!("/srv/data/{i}")))
        .collect();
    insert(&h, &lines).await;

    let mut seen = Vec::new();
    let mut before: Option<i64> = None;
    loop {
        let uri = match before {
            Some(b) => format!("/api/events?limit=100&before_id={b}"),
            None => "/api/events?limit=100".to_owned(),
        };
        let (status, _, body) = send(&h, get(&uri, Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        seen.extend(
            body["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["id"].as_i64().unwrap()),
        );
        match body["next_before_id"].as_i64() {
            Some(b) => before = Some(b),
            None => break,
        }
    }
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(seen.len(), 250);
    assert_eq!(unique.len(), 250);
}

/// I08: search covers the whole history, not only the latest page.
#[tokio::test]
async fn search_covers_all_history() {
    let h = Harness::new().await;
    let cookie = login(&h).await;
    let mut lines = vec![ev(0, "data", "/srv/data/Needle-Report.pdf")];
    lines.extend((1..300).map(|i| ev(i, "data", &format!("/srv/data/ordinary-{i}.txt"))));
    insert(&h, &lines).await;

    let (status, _, body) = send(&h, get("/api/events?q=needle-rep&limit=10", Some(&cookie))).await;
    assert_eq!(status, StatusCode::OK);
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["path"], "/srv/data/Needle-Report.pdf");

    let (status, _, _) = send(&h, get("/api/events?q=ab", Some(&cookie))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // FTS syntax in the query is matched literally, not interpreted.
    let (status, _, _) = send(&h, get("/api/events?q=%22%20OR%20*", Some(&cookie))).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn filters_and_facets() {
    let h = Harness::new().await;
    let cookie = login(&h).await;
    insert(
        &h,
        &[
            ev(1, "data", "/srv/data/a"),
            ev(2, "other", "/srv/other/b"),
            ev(3, "data", "/srv/data/c"),
        ],
    )
    .await;
    let (_, _, body) = send(&h, get("/api/events?share=other", Some(&cookie))).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    let (_, _, body) = send(&h, get("/api/events?share=", Some(&cookie))).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 3);
    let (_, _, body) = send(&h, get("/api/events?result=fail", Some(&cookie))).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 0);
    let (_, _, body) = send(&h, get("/api/facets", Some(&cookie))).await;
    assert_eq!(body["share"], json!(["data", "other"]));
    assert_eq!(body["op"], json!(["unlinkat"]));
}

#[tokio::test]
async fn security_headers() {
    let h = Harness::new().await;
    let (_, headers, _) = send(&h, get("/api/events", None)).await;
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert!(
        headers[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
}

/// Reads SSE frames until `want` events of type `kind` arrive or the stream ends.
struct SseReader {
    body: Body,
    buf: String,
}

impl SseReader {
    async fn next(&mut self) -> Option<(String, String)> {
        loop {
            if let Some(i) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..i + 2).collect();
                let mut kind = String::from("message");
                let mut data = String::new();
                for l in block.lines() {
                    if let Some(v) = l.strip_prefix("event:") {
                        kind = v.trim().to_owned();
                    } else if let Some(v) = l.strip_prefix("data:") {
                        data.push_str(v.trim());
                    }
                }
                if data.is_empty() && kind == "message" {
                    continue; // keep-alive comment
                }
                return Some((kind, data));
            }
            let frame = tokio::time::timeout(Duration::from_secs(5), self.body.frame())
                .await
                .ok()??;
            if let Ok(bytes) = frame.unwrap().into_data() {
                self.buf.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
    }
}

async fn open_stream(h: &Harness, uri: &str, cookie: &str, last_id: Option<i64>) -> SseReader {
    let mut b = Request::get(uri).header(header::COOKIE, cookie);
    if let Some(id) = last_id {
        b = b.header("last-event-id", id.to_string());
    }
    let res = h
        .router()
        .oneshot(b.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    SseReader {
        body: res.into_body(),
        buf: String::new(),
    }
}

/// R037 + I10: the live stream applies the filters server-side and closes
/// as soon as its session logs out.
#[tokio::test]
async fn stream_filters_and_closes_on_logout() {
    let h = Harness::new().await;
    let cookie = login(&h).await;
    let mut s = open_stream(&h, "/api/events/stream?share=data", &cookie, None).await;

    for e in insert(
        &h,
        &[ev(1, "other", "/srv/other/x"), ev(2, "data", "/srv/data/y")],
    )
    .await
    {
        h.state.events.send(Arc::new(e)).unwrap();
    }
    let (kind, data) = s.next().await.unwrap();
    assert_eq!(kind, "event");
    let v: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(v["path"], "/srv/data/y");

    send(&h, post_json("/api/auth/logout", json!({}), Some(&cookie))).await;
    let (kind, _) = s.next().await.unwrap();
    assert_eq!(kind, "logout");
    assert!(s.next().await.is_none(), "stream must end after logout");
}

/// Reconnecting with Last-Event-ID replays what was missed.
#[tokio::test]
async fn stream_resumes_from_last_event_id() {
    let h = Harness::new().await;
    let cookie = login(&h).await;
    let first = insert(&h, &[ev(1, "data", "/srv/data/1")]).await;
    insert(
        &h,
        &[ev(2, "data", "/srv/data/2"), ev(3, "data", "/srv/data/3")],
    )
    .await;

    let mut s = open_stream(&h, "/api/events/stream", &cookie, Some(first[0].id)).await;
    let mut paths = Vec::new();
    for _ in 0..2 {
        let (kind, data) = s.next().await.unwrap();
        assert_eq!(kind, "event");
        let v: Value = serde_json::from_str(&data).unwrap();
        paths.push(v["path"].as_str().unwrap().to_owned());
    }
    assert_eq!(paths, vec!["/srv/data/2", "/srv/data/3"]);
}

/// Numbers inside the flattened filters used to be rejected as strings.
#[tokio::test]
async fn time_filters_parse() {
    let h = Harness::new().await;
    let cookie = login(&h).await;
    let (status, _, body) = send(&h, get("/api/events?from=1&to=2", Some(&cookie))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, _) = send(&h, get("/api/events?from=abc", Some(&cookie))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn histogram_counts_per_bucket() {
    let h = Harness::new().await;
    let cookie = login(&h).await;
    let at = |t: &str, share: &str, result: &str| {
        format!("2026-12-05T10:{t}Z [SMB AUDIT] alice|10.0.0.5|pc-01|{share}|unlinkat|{result}|/p")
    };
    insert(
        &h,
        &[
            at("00:01", "data", "ok"),
            at("00:59", "data", "fail (Permission denied)"),
            at("01:30", "other", "ok"),
            at("03:00", "data", "ok"),
            at("05:00", "data", "ok"),
        ],
    )
    .await;
    // 10:00 to 10:04 UTC in one-minute buckets; 10:05 is outside.
    let from = 1_796_464_800_000_000_i64;
    let to = from + 4 * 60_000_000;
    let uri = format!("/api/histogram?from={from}&to={to}&interval=60000000");
    let (status, _, body) = send(&h, get(&uri, Some(&cookie))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["buckets"],
        json!([
            {"t": from, "ok": 1, "fail": 1},
            {"t": from + 60_000_000, "ok": 1, "fail": 0},
            {"t": from + 180_000_000, "ok": 1, "fail": 0},
        ])
    );

    // Filters apply.
    let (_, _, body) = send(&h, get(&format!("{uri}&share=other"), Some(&cookie))).await;
    assert_eq!(
        body["buckets"],
        json!([{"t": from + 60_000_000, "ok": 1, "fail": 0}])
    );

    // Buckets count from the origin; events before `from` are left out.
    let uri2 = format!(
        "/api/histogram?origin={from}&from={}&to={to}&interval=120000000",
        from + 30_000_000
    );
    let (_, _, body) = send(&h, get(&uri2, Some(&cookie))).await;
    assert_eq!(
        body["buckets"],
        json!([
            {"t": from, "ok": 1, "fail": 1},
            {"t": from + 120_000_000, "ok": 1, "fail": 0},
        ])
    );

    // Bad requests.
    for bad in [
        format!("/api/histogram?from={from}&interval=60000000"),
        format!("/api/histogram?from={to}&to={from}&interval=60000000"),
        format!("/api/histogram?from={from}&to={to}&interval=1"),
        format!("/api/histogram?from=0&to={to}&interval=1000000"),
        format!("/api/histogram?origin={to}&from={from}&to={to}&interval=60000000"),
    ] {
        let (status, _, _) = send(&h, get(&bad, Some(&cookie))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
}
