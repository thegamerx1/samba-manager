//! Single local admin, server-side sessions.
//!
//! The cookie holds a random token; only its SHA-256 is stored. Logging out
//! deletes the row and tells open live streams to close. Changing the
//! password in the config invalidates every session (`credential_tag`).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use argon2::password_hash::PasswordVerifier;
use argon2::password_hash::phc::PasswordHash;
use axum::extract::{ConnectInfo, FromRef, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{HeaderMap, header};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::api::{ApiError, AppState};
use crate::config::AuthConfig;
use crate::store::now_us;

pub const COOKIE: &str = "sm_session";

/// Failed logins allowed per address in `WINDOW`.
const MAX_FAILURES_PER_IP: u32 = 5;
/// Failed logins allowed in total in `WINDOW`, against distributed guessing.
const MAX_FAILURES_GLOBAL: u32 = 50;
const WINDOW: Duration = Duration::from_secs(15 * 60);

pub struct Auth {
    pub config: AuthConfig,
    pub credential_tag: String,
    limiter: Mutex<Limiter>,
}

#[derive(Default)]
struct Limiter {
    per_ip: HashMap<IpAddr, (u32, Instant)>,
    global: (u32, Option<Instant>),
}

impl Auth {
    pub fn new(config: AuthConfig) -> Self {
        let credential_tag =
            sha256_hex(format!("{}\n{}", config.username, config.password_hash).as_bytes());
        Auth {
            config,
            credential_tag,
            limiter: Mutex::new(Limiter::default()),
        }
    }

    /// `Err(seconds)` if the address (or everyone) must wait before trying again.
    pub fn check_rate(&self, ip: IpAddr) -> Result<(), u64> {
        let mut l = self.limiter.lock().unwrap();
        let now = Instant::now();
        l.per_ip.retain(|_, (_, t)| now.duration_since(*t) < WINDOW);
        if let Some(t) = l.global.1
            && now.duration_since(t) >= WINDOW
        {
            l.global = (0, None);
        }
        let wait = |t: Instant| (WINDOW - now.duration_since(t)).as_secs().max(1);
        if let Some((n, t)) = l.per_ip.get(&ip)
            && *n >= MAX_FAILURES_PER_IP
        {
            return Err(wait(*t));
        }
        if let (n, Some(t)) = l.global
            && n >= MAX_FAILURES_GLOBAL
        {
            return Err(wait(t));
        }
        Ok(())
    }

    pub fn record_failure(&self, ip: IpAddr) {
        let mut l = self.limiter.lock().unwrap();
        let now = Instant::now();
        let e = l.per_ip.entry(ip).or_insert((0, now));
        e.0 += 1;
        l.global.0 += 1;
        l.global.1.get_or_insert(now);
    }

    pub fn record_success(&self, ip: IpAddr) {
        self.limiter.lock().unwrap().per_ip.remove(&ip);
    }

    /// Checks both fields. Always runs the password hash so timing does not
    /// reveal whether the username was right.
    pub fn verify(&self, username: &str, password: &str) -> bool {
        let hash = PasswordHash::new(&self.config.password_hash).expect("validated at startup");
        let password_ok = argon2::Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok();
        let user_ok = constant_time_eq(username.as_bytes(), self.config.username.as_bytes());
        password_ok && user_ok
    }

    pub fn cookie(&self, token: &str) -> String {
        let max_age = u64::from(self.config.max_session_hours) * 3600;
        let secure = if self.config.secure_cookie {
            "; Secure"
        } else {
            ""
        };
        format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}")
    }

    pub fn clear_cookie(&self) -> String {
        let secure = if self.config.secure_cookie {
            "; Secure"
        } else {
            ""
        };
        format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0{secure}")
    }

    pub fn client_ip(&self, headers: &HeaderMap, peer: SocketAddr) -> IpAddr {
        if self.config.trust_proxy
            && let Some(ip) = headers
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit(',').next())
                .and_then(|v| v.trim().parse().ok())
        {
            return ip;
        }
        peer.ip()
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let ha = Sha256::digest(a);
    let hb = Sha256::digest(b);
    ha.iter()
        .zip(hb.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    hex::encode(bytes)
}

pub async fn create_session(pool: &SqlitePool, auth: &Auth, ip: IpAddr) -> anyhow::Result<String> {
    let token = new_token();
    let now = now_us();
    sqlx::query(
        "INSERT INTO sessions (token_hash, created_us, last_seen_us, client_ip, credential_tag) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(sha256_hex(token.as_bytes()))
    .bind(now)
    .bind(now)
    .bind(ip.to_string())
    .bind(&auth.credential_tag)
    .execute(pool)
    .await?;
    Ok(token)
}

pub async fn delete_session(pool: &SqlitePool, token_hash: &str) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
        .bind(token_hash)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete_expired_sessions(pool: &SqlitePool, auth: &Auth) -> anyhow::Result<u64> {
    let (idle, max) = limits_us(auth);
    let now = now_us();
    let r = sqlx::query(
        "DELETE FROM sessions WHERE last_seen_us < ? OR created_us < ? OR credential_tag != ?",
    )
    .bind(now - idle)
    .bind(now - max)
    .bind(&auth.credential_tag)
    .execute(pool)
    .await?;
    Ok(r.rows_affected())
}

fn limits_us(auth: &Auth) -> (i64, i64) {
    (
        i64::from(auth.config.idle_timeout_minutes) * 60 * 1_000_000,
        i64::from(auth.config.max_session_hours) * 3600 * 1_000_000,
    )
}

/// Is the session still valid? Refreshes `last_seen` at most once a minute.
pub async fn session_valid(
    pool: &SqlitePool,
    auth: &Auth,
    token_hash: &str,
) -> anyhow::Result<bool> {
    let row: Option<(i64, i64, String)> = sqlx::query_as(
        "SELECT created_us, last_seen_us, credential_tag FROM sessions WHERE token_hash = ?",
    )
    .bind(token_hash)
    .fetch_optional(pool)
    .await?;
    let Some((created, last_seen, tag)) = row else {
        return Ok(false);
    };
    let (idle, max) = limits_us(auth);
    let now = now_us();
    if tag != auth.credential_tag || now - last_seen > idle || now - created > max {
        delete_session(pool, token_hash).await?;
        return Ok(false);
    }
    if now - last_seen > 60_000_000 {
        sqlx::query("UPDATE sessions SET last_seen_us = ? WHERE token_hash = ?")
            .bind(now)
            .bind(token_hash)
            .execute(pool)
            .await?;
    }
    Ok(true)
}

pub fn token_from_headers(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v.to_owned())
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Extractor for routes that need a logged-in admin.
pub struct Session {
    pub token_hash: String,
}

impl<S> FromRequestParts<S> for Session
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let app = AppState::from_ref(state);
        let token = token_from_headers(&parts.headers).ok_or(ApiError::Unauthorized)?;
        let token_hash = sha256_hex(token.as_bytes());
        if session_valid(&app.pool, &app.auth, &token_hash).await? {
            Ok(Session { token_hash })
        } else {
            Err(ApiError::Unauthorized)
        }
    }
}

/// Client address, honoring `trust_proxy`.
pub struct ClientIp(pub IpAddr);

impl<S> FromRequestParts<S> for ClientIp
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let app = AppState::from_ref(state);
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0)
            .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 0)));
        Ok(ClientIp(app.auth.client_ip(&parts.headers, peer)))
    }
}
