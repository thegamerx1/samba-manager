//! Daily housekeeping: retention, expired sessions, backups.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use sqlx::SqlitePool;
use tokio::sync::watch;

use crate::auth::{self, Auth};
use crate::config::Config;
use crate::store::now_us;

const REJECTED_RETENTION_DAYS: i64 = 30;
const DAY_US: i64 = 86_400 * 1_000_000;

pub async fn run(
    pool: SqlitePool,
    config: Config,
    auth: std::sync::Arc<Auth>,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        if let Err(e) = once(&pool, &config, &auth).await {
            tracing::error!("maintenance failed: {e:#}");
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(24 * 3600)) => {}
            _ = shutdown.changed() => return,
        }
    }
}

pub async fn once(pool: &SqlitePool, config: &Config, auth: &Auth) -> Result<()> {
    let sessions = auth::delete_expired_sessions(pool, auth).await?;
    let now = now_us();
    let mut events = 0;
    if config.retention_days > 0 {
        events = sqlx::query("DELETE FROM events WHERE ts_us < ?")
            .bind(now - i64::from(config.retention_days) * DAY_US)
            .execute(pool)
            .await?
            .rows_affected();
    }
    let rejected = sqlx::query("DELETE FROM rejected WHERE received_us < ?")
        .bind(now - REJECTED_RETENTION_DAYS * DAY_US)
        .execute(pool)
        .await?
        .rows_affected();
    tracing::info!(events, rejected, sessions, "retention done");
    if let Some(dir) = &config.backup_dir
        && backup_due(dir)
    {
        backup(pool, dir, config.backup_keep).await?;
    }
    Ok(())
}

/// One backup a day, even when the service restarts often: frequent restarts
/// must not push the older daily backups out of `backup_keep`.
fn backup_due(dir: &Path) -> bool {
    let newest = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| is_backup(&e.path()))
        .filter_map(|e| e.metadata().ok()?.modified().ok())
        .max();
    newest.is_none_or(|t| {
        t.elapsed()
            .is_ok_and(|age| age >= Duration::from_secs(20 * 3600))
    })
}

fn is_backup(p: &Path) -> bool {
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("samba-manager-") && n.ends_with(".db"))
}

/// Consistent copy with `VACUUM INTO`, keeping the newest `keep` files.
pub async fn backup(pool: &SqlitePool, dir: &Path, keep: u32) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let stamp = time::OffsetDateTime::now_utc().format(time::macros::format_description!(
        "[year][month][day]-[hour][minute][second]"
    ))?;
    let target = dir.join(format!("samba-manager-{stamp}.db"));
    sqlx::query("VACUUM INTO ?")
        .bind(target.to_string_lossy().into_owned())
        .execute(pool)
        .await
        .with_context(|| format!("backup to {} failed", target.display()))?;
    tracing::info!("backup written to {}", target.display());

    let mut backups: Vec<_> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| is_backup(p))
        .collect();
    backups.sort();
    let excess = backups.len().saturating_sub(keep.max(1) as usize);
    for old in &backups[..excess] {
        std::fs::remove_file(old).with_context(|| format!("cannot remove {}", old.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_due_only_when_none_is_recent() {
        let dir = tempfile::tempdir().unwrap();
        assert!(backup_due(dir.path()));
        std::fs::write(dir.path().join("unrelated.txt"), "").unwrap();
        assert!(backup_due(dir.path()));
        std::fs::write(dir.path().join("samba-manager-20261206-000000.db"), "").unwrap();
        assert!(!backup_due(dir.path()));
    }

    #[tokio::test]
    async fn backup_keeps_newest() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::store::open(&dir.path().join("db.sqlite"))
            .await
            .unwrap();
        let backups = dir.path().join("backups");
        std::fs::create_dir_all(&backups).unwrap();
        for old in [
            "samba-manager-20200101-000000.db",
            "samba-manager-20200102-000000.db",
        ] {
            std::fs::write(backups.join(old), "").unwrap();
        }
        backup(&pool, &backups, 2).await.unwrap();
        let mut names: Vec<_> = std::fs::read_dir(&backups)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names.len(), 2);
        assert_eq!(names[0], "samba-manager-20200102-000000.db");
    }
}
