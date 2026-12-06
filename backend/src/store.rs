use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{QueryBuilder, Sqlite, SqlitePool};

use crate::parser::ParsedLine;

pub const MAX_PAGE: u32 = 500;
pub const DEFAULT_PAGE: u32 = 100;
pub const MAX_FACET_VALUES: i64 = 1000;
pub const MAX_BUCKETS: i64 = 1000;

pub async fn open(path: &Path) -> Result<SqlitePool> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("cannot create database directory {}", dir.display()))?;
    }
    let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}", path.display()))?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(10))
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(8)
        .connect_with(opts)
        .await
        .with_context(|| format!("cannot open database {}", path.display()))?;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .context("database migration failed")?;
    Ok(pool)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Event {
    pub id: i64,
    pub ts_us: i64,
    pub user: String,
    pub client_ip: String,
    pub client_name: String,
    pub share: String,
    pub op: String,
    pub success: bool,
    pub fail_reason: Option<String>,
    pub access_mask: Option<i64>,
    pub path: Option<String>,
    pub path2: Option<String>,
    pub extra: Vec<String>,
    pub raw: String,
}

#[derive(sqlx::FromRow)]
struct EventRow {
    id: i64,
    ts_us: i64,
    user: String,
    client_ip: String,
    client_name: String,
    share: String,
    op: String,
    success: bool,
    fail_reason: Option<String>,
    access_mask: Option<i64>,
    path: Option<String>,
    path2: Option<String>,
    extra: String,
    raw: String,
}

impl From<EventRow> for Event {
    fn from(r: EventRow) -> Self {
        Event {
            id: r.id,
            ts_us: r.ts_us,
            user: r.user,
            client_ip: r.client_ip,
            client_name: r.client_name,
            share: r.share,
            op: r.op,
            success: r.success,
            fail_reason: r.fail_reason,
            access_mask: r.access_mask,
            path: r.path,
            path2: r.path2,
            extra: serde_json::from_str(&r.extra).unwrap_or_default(),
            raw: r.raw,
        }
    }
}

macro_rules! event_columns {
    () => {
        "id, ts_us, user, client_ip, client_name, share, op, success, \
         fail_reason, access_mask, path, path2, extra, raw"
    };
}
const EVENT_COLUMNS: &str = event_columns!();

/// A line read from the log, with its position.
#[derive(Debug, Clone)]
pub enum Line {
    Parsed {
        offset: u64,
        parsed: Box<ParsedLine>,
        raw: String,
    },
    Rejected {
        offset: u64,
        reason: String,
        raw: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IngestState {
    pub generation: i64,
    pub dev: u64,
    pub inode: u64,
    pub fingerprint: Option<String>,
    pub offset: u64,
}

pub async fn load_state(pool: &SqlitePool) -> Result<Option<IngestState>> {
    let row: Option<(i64, i64, i64, Option<String>, i64)> = sqlx::query_as(
        "SELECT generation, dev, inode, fingerprint, offset FROM ingest_state WHERE id = 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(
        |(generation, dev, inode, fingerprint, offset)| IngestState {
            generation,
            dev: dev as u64,
            inode: inode as u64,
            fingerprint,
            offset: offset as u64,
        },
    ))
}

/// Store a batch of lines and the new checkpoint in one transaction, so a
/// line is never stored twice and never skipped. Returns the new events.
pub async fn commit_batch(
    pool: &SqlitePool,
    state: &IngestState,
    lines: &[Line],
) -> Result<Vec<Event>> {
    let mut tx = pool.begin().await?;
    let now = now_us();
    let mut inserted = Vec::new();
    for line in lines {
        match line {
            Line::Parsed {
                offset,
                parsed: p,
                raw,
            } => {
                let row: Option<EventRow> = sqlx::query_as(concat!(
                    "INSERT INTO events (src_file, src_offset, ts_us, user, client_ip, client_name, share, op, \
                     success, fail_reason, access_mask, path, path2, extra, raw) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
                     ON CONFLICT (src_file, src_offset) DO NOTHING RETURNING ",
                    event_columns!()
                ))
                .bind(state.generation)
                .bind(*offset as i64)
                .bind(p.ts_us)
                .bind(&p.user)
                .bind(&p.client_ip)
                .bind(&p.client_name)
                .bind(&p.share)
                .bind(&p.op)
                .bind(p.success)
                .bind(&p.fail_reason)
                .bind(p.access_mask.map(i64::from))
                .bind(&p.path)
                .bind(&p.path2)
                .bind(serde_json::to_string(&p.extra)?)
                .bind(raw)
                .fetch_optional(&mut *tx)
                .await?;
                inserted.extend(row.map(Event::from));
            }
            Line::Rejected {
                offset,
                reason,
                raw,
            } => {
                sqlx::query(
                    "INSERT INTO rejected (received_us, src_file, src_offset, reason, raw) VALUES (?, ?, ?, ?, ?) \
                     ON CONFLICT (src_file, src_offset) DO NOTHING",
                )
                .bind(now)
                .bind(state.generation)
                .bind(*offset as i64)
                .bind(reason)
                .bind(raw)
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    save_state(&mut tx, state).await?;
    tx.commit().await?;
    Ok(inserted)
}

pub async fn save_state(conn: &mut sqlx::SqliteConnection, s: &IngestState) -> Result<()> {
    sqlx::query(
        "INSERT INTO ingest_state (id, generation, dev, inode, fingerprint, offset, updated_us) \
         VALUES (1, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (id) DO UPDATE SET generation = excluded.generation, dev = excluded.dev, \
         inode = excluded.inode, fingerprint = excluded.fingerprint, offset = excluded.offset, \
         updated_us = excluded.updated_us",
    )
    .bind(s.generation)
    .bind(s.dev as i64)
    .bind(s.inode as i64)
    .bind(&s.fingerprint)
    .bind(s.offset as i64)
    .bind(now_us())
    .execute(conn)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ResultFilter {
    Ok,
    Fail,
}

/// Filters shared by the list endpoint and the live stream.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Filters {
    pub share: Option<String>,
    pub user: Option<String>,
    pub client_ip: Option<String>,
    pub client_name: Option<String>,
    pub op: Option<String>,
    pub result: Option<ResultFilter>,
    /// Inclusive lower bound, microseconds since epoch.
    #[serde(default, deserialize_with = "opt_i64")]
    pub from: Option<i64>,
    /// Exclusive upper bound, microseconds since epoch.
    #[serde(default, deserialize_with = "opt_i64")]
    pub to: Option<i64>,
    /// Path substring, at least 3 characters.
    pub q: Option<String>,
}

/// `#[serde(flatten)]` hands query values over as strings, so numbers inside
/// `Filters` have to be parsed by hand.
fn opt_i64<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum NumOrStr {
        Num(i64),
        Str(String),
    }
    match Option::<NumOrStr>::deserialize(d)? {
        None => Ok(None),
        Some(NumOrStr::Num(n)) => Ok(Some(n)),
        Some(NumOrStr::Str(s)) if s.trim().is_empty() => Ok(None),
        Some(NumOrStr::Str(s)) => s
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| serde::de::Error::custom(format!("not a number: {s:?}"))),
    }
}

impl Filters {
    /// Drop empty strings so `?share=` means "no filter".
    pub fn normalized(mut self) -> Self {
        for f in [
            &mut self.share,
            &mut self.user,
            &mut self.client_ip,
            &mut self.client_name,
            &mut self.op,
            &mut self.q,
        ] {
            if f.as_deref().is_some_and(|s| s.trim().is_empty()) {
                *f = None;
            }
        }
        self
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(q) = &self.q
            && q.trim().chars().count() < 3
        {
            return Err("search needs at least 3 characters".into());
        }
        Ok(())
    }

    /// Same semantics as the SQL query, for events coming from the live feed.
    pub fn matches(&self, e: &Event) -> bool {
        let eq = |f: &Option<String>, v: &str| f.as_deref().is_none_or(|f| f == v);
        eq(&self.share, &e.share)
            && eq(&self.user, &e.user)
            && eq(&self.client_ip, &e.client_ip)
            && eq(&self.client_name, &e.client_name)
            && eq(&self.op, &e.op)
            && self
                .result
                .is_none_or(|r| (r == ResultFilter::Ok) == e.success)
            && self.from.is_none_or(|f| e.ts_us >= f)
            && self.to.is_none_or(|t| e.ts_us < t)
            && self.q.as_deref().is_none_or(|q| {
                let q = q.trim().to_lowercase();
                [&e.path, &e.path2]
                    .iter()
                    .any(|p| p.as_deref().is_some_and(|p| p.to_lowercase().contains(&q)))
            })
    }

    fn push_where(&self, qb: &mut QueryBuilder<Sqlite>) {
        qb.push(" WHERE 1 = 1");
        for (col, val) in [
            ("share", &self.share),
            ("user", &self.user),
            ("client_ip", &self.client_ip),
            ("client_name", &self.client_name),
            ("op", &self.op),
        ] {
            if let Some(v) = val {
                qb.push(format!(" AND {col} = ")).push_bind(v.clone());
            }
        }
        if let Some(r) = self.result {
            qb.push(" AND success = ").push_bind(r == ResultFilter::Ok);
        }
        if let Some(f) = self.from {
            qb.push(" AND ts_us >= ").push_bind(f);
        }
        if let Some(t) = self.to {
            qb.push(" AND ts_us < ").push_bind(t);
        }
        if let Some(q) = &self.q {
            // Quote as an FTS5 string so the input is matched literally.
            let phrase = format!("\"{}\"", q.trim().replace('"', "\"\""));
            qb.push(" AND id IN (SELECT rowid FROM events_fts WHERE events_fts MATCH ")
                .push_bind(phrase)
                .push(")");
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub items: Vec<Event>,
    /// Pass as `before_id` to get the next (older) page. `None` when there is no more.
    pub next_before_id: Option<i64>,
}

/// Newest first, keyset pagination on id.
pub async fn list_events(
    pool: &SqlitePool,
    f: &Filters,
    before_id: Option<i64>,
    limit: u32,
) -> Result<Page> {
    let limit = limit.clamp(1, MAX_PAGE);
    let mut qb = QueryBuilder::<Sqlite>::new(format!("SELECT {EVENT_COLUMNS} FROM events"));
    f.push_where(&mut qb);
    if let Some(b) = before_id {
        qb.push(" AND id < ").push_bind(b);
    }
    qb.push(" ORDER BY id DESC LIMIT ")
        .push_bind(i64::from(limit) + 1);
    let mut rows: Vec<EventRow> = qb.build_query_as().fetch_all(pool).await?;
    let more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    let items: Vec<Event> = rows.into_iter().map(Event::from).collect();
    let next_before_id = if more {
        items.last().map(|e| e.id)
    } else {
        None
    };
    Ok(Page {
        items,
        next_before_id,
    })
}

/// Events after `after_id` (oldest first), for resuming the live stream.
pub async fn events_after(
    pool: &SqlitePool,
    f: &Filters,
    after_id: i64,
    limit: u32,
) -> Result<Vec<Event>> {
    let mut qb = QueryBuilder::<Sqlite>::new(format!("SELECT {EVENT_COLUMNS} FROM events"));
    f.push_where(&mut qb);
    qb.push(" AND id > ").push_bind(after_id);
    qb.push(" ORDER BY id ASC LIMIT ")
        .push_bind(i64::from(limit));
    let rows: Vec<EventRow> = qb.build_query_as().fetch_all(pool).await?;
    Ok(rows.into_iter().map(Event::from).collect())
}

pub async fn latest_event_id(pool: &SqlitePool) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM events")
            .fetch_one(pool)
            .await?,
    )
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Bucket {
    /// Bucket start, microseconds since epoch.
    pub t: i64,
    pub ok: i64,
    pub fail: i64,
}

/// Event counts per `interval` counted from `origin`, split by result.
/// `origin` must not be after `f.from`. Empty buckets are left out.
pub async fn histogram(
    pool: &SqlitePool,
    f: &Filters,
    origin: i64,
    interval: i64,
) -> Result<Vec<Bucket>> {
    let mut qb = QueryBuilder::<Sqlite>::new("SELECT (ts_us - ");
    qb.push_bind(origin)
        .push(") / ")
        .push_bind(interval)
        .push(" AS b, SUM(success), COUNT(*) - SUM(success) FROM events");
    f.push_where(&mut qb);
    qb.push(" GROUP BY b ORDER BY b");
    let rows: Vec<(i64, i64, i64)> = qb.build_query_as().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|(b, ok, fail)| Bucket {
            t: origin + b * interval,
            ok,
            fail,
        })
        .collect())
}

#[derive(Debug, Serialize, Default)]
pub struct Facets {
    pub share: Vec<String>,
    pub user: Vec<String>,
    pub client_ip: Vec<String>,
    pub client_name: Vec<String>,
    pub op: Vec<String>,
    pub oldest_ts_us: Option<i64>,
}

pub async fn facets(pool: &SqlitePool) -> Result<Facets> {
    async fn distinct(pool: &SqlitePool, col: &str) -> Result<Vec<String>> {
        // `col` is one of the fixed column names below, never user input.
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT DISTINCT {col} FROM events ORDER BY {col} LIMIT {MAX_FACET_VALUES}"
        )))
        .fetch_all(pool)
        .await?)
    }
    Ok(Facets {
        share: distinct(pool, "share").await?,
        user: distinct(pool, "user").await?,
        client_ip: distinct(pool, "client_ip").await?,
        client_name: distinct(pool, "client_name").await?,
        op: distinct(pool, "op").await?,
        oldest_ts_us: sqlx::query_scalar("SELECT MIN(ts_us) FROM events")
            .fetch_one(pool)
            .await?,
    })
}

#[derive(Debug, Serialize, Default)]
pub struct Counts {
    pub events: i64,
    pub rejected: i64,
}

pub async fn counts(pool: &SqlitePool) -> Result<Counts> {
    let (events, rejected): (i64, i64) =
        sqlx::query_as("SELECT (SELECT COUNT(*) FROM events), (SELECT COUNT(*) FROM rejected)")
            .fetch_one(pool)
            .await?;
    Ok(Counts { events, rejected })
}

pub fn now_us() -> i64 {
    (time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000) as i64
}
