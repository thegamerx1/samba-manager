#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use samba_manager::api::{self, AppState};
use samba_manager::auth::Auth;
use samba_manager::config::{AuthConfig, Config, hash_password};
use samba_manager::ingest::{self, Follower};
use samba_manager::store;
use sqlx::SqlitePool;
use tokio::sync::{broadcast, watch};

pub const PASSWORD: &str = "correct horse battery";

pub struct Harness {
    pub dir: tempfile::TempDir,
    pub config: Config,
    pub pool: SqlitePool,
    pub state: AppState,
    shutdown_tx: Option<watch::Sender<bool>>,
    ingest_task: Option<tokio::task::JoinHandle<()>>,
}

pub fn config(dir: &Path) -> Config {
    Config {
        listen: "127.0.0.1:0".parse().unwrap(),
        database: dir.join("db.sqlite"),
        log_file: dir.join("audit.log"),
        rotated_file: None,
        retention_days: 0,
        backup_dir: None,
        backup_keep: 2,
        auth: AuthConfig {
            username: "admin".into(),
            password_hash: hash_password(PASSWORD).unwrap(),
            idle_timeout_minutes: 60,
            max_session_hours: 24,
            secure_cookie: false,
            trust_proxy: false,
        },
    }
}

impl Harness {
    pub async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = config(dir.path());
        Self::with(dir, config).await
    }

    pub async fn with(dir: tempfile::TempDir, config: Config) -> Self {
        let pool = store::open(&config.database).await.unwrap();
        let (events, _) = broadcast::channel(1024);
        let (revoked, _) = broadcast::channel(64);
        let (shutdown_tx, shutdown) = watch::channel(false);
        let state = AppState {
            pool: pool.clone(),
            auth: Arc::new(Auth::new(config.auth.clone())),
            events,
            revoked,
            ingest: ingest::new_status(&config.log_file),
            shutdown,
        };
        Harness {
            dir,
            config,
            pool,
            state,
            shutdown_tx: Some(shutdown_tx),
            ingest_task: None,
        }
    }

    pub fn log_path(&self) -> PathBuf {
        self.config.log_file.clone()
    }

    pub fn start_ingest(&mut self) {
        let f = Follower {
            pool: self.pool.clone(),
            log_file: self.config.log_file.clone(),
            rotated_file: self.config.rotated_file(),
            events: self.state.events.clone(),
            status: self.state.ingest.clone(),
        };
        self.ingest_task = Some(tokio::spawn(ingest::supervise(
            f,
            self.state.shutdown.clone(),
        )));
    }

    /// Stops the follower and the server state, like a service stop.
    pub async fn stop(mut self) -> (tempfile::TempDir, Config) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(true);
        }
        if let Some(t) = self.ingest_task.take() {
            tokio::time::timeout(Duration::from_secs(5), t)
                .await
                .unwrap()
                .unwrap();
        }
        self.pool.close().await;
        (self.dir, self.config)
    }

    pub fn router(&self) -> axum::Router {
        api::router(self.state.clone())
    }

    pub async fn count(&self) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM events")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    pub async fn count_rejected(&self) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM rejected")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    pub async fn paths(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT COALESCE(path2, path, '') FROM events ORDER BY id")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    /// Waits until the events table has `n` rows.
    pub async fn wait_for(&self, n: i64) {
        for _ in 0..200 {
            if self.count().await == n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("expected {n} events, have {}", self.count().await);
    }

    /// Asserts the count stays at `n` for a while.
    pub async fn stays_at(&self, n: i64) {
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(self.count().await, n);
    }
}

pub fn line(n: usize, op: &str, args: &str) -> String {
    format!(
        "2026-12-05T10:00:00.{n:06}+00:00 [SMB AUDIT] alice|10.0.0.5|pc-01|data|{op}|ok|{args}\n"
    )
}

pub fn append(path: &Path, text: &str) {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    f.write_all(text.as_bytes()).unwrap();
}
