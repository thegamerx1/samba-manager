use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use argon2::password_hash::phc::PasswordHash;
use serde::Deserialize;

pub const DEFAULT_CONFIG_PATH: &str = "/etc/samba-manager/config.toml";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Address to serve plain HTTP on. Put a reverse proxy in front for HTTPS.
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    /// SQLite database file.
    #[serde(default = "default_database")]
    pub database: PathBuf,
    /// Audit log written by rsyslog.
    #[serde(default = "default_log_file")]
    pub log_file: PathBuf,
    /// Where logrotate moves `log_file`. Used to finish a rotated file after downtime.
    #[serde(default)]
    pub rotated_file: Option<PathBuf>,
    /// Delete events older than this many days. 0 keeps everything.
    #[serde(default = "default_retention_days")]
    pub retention_days: u32,
    /// Directory for the daily SQLite backup. Unset disables backups.
    #[serde(default)]
    pub backup_dir: Option<PathBuf>,
    #[serde(default = "default_backup_keep")]
    pub backup_keep: u32,
    pub auth: AuthConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthConfig {
    #[serde(default = "default_username")]
    pub username: String,
    /// Argon2 PHC string from `samba-manager hash-password`.
    pub password_hash: String,
    /// Log out after this many minutes without requests.
    #[serde(default = "default_idle_minutes")]
    pub idle_timeout_minutes: u32,
    /// Log out this many hours after login, regardless of activity.
    #[serde(default = "default_max_hours")]
    pub max_session_hours: u32,
    /// Mark the session cookie `Secure`. Turn on when served through HTTPS.
    #[serde(default)]
    pub secure_cookie: bool,
    /// Trust the last `X-Forwarded-For` entry as the client address.
    /// Only enable when the app is reachable exclusively through your proxy.
    #[serde(default)]
    pub trust_proxy: bool,
}

fn default_listen() -> SocketAddr {
    "0.0.0.0:8080".parse().unwrap()
}
fn default_database() -> PathBuf {
    "/var/lib/samba-manager/samba-manager.db".into()
}
fn default_log_file() -> PathBuf {
    "/var/log/samba/audit.log".into()
}
fn default_retention_days() -> u32 {
    365
}
fn default_backup_keep() -> u32 {
    7
}
fn default_username() -> String {
    "admin".into()
}
fn default_idle_minutes() -> u32 {
    480
}
fn default_max_hours() -> u32 {
    24 * 7
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config file {}", path.display()))?;
        let config: Config = toml::from_str(&text)
            .with_context(|| format!("invalid config file {}", path.display()))?;
        config.validate()?;
        Ok(config)
    }

    pub fn rotated_file(&self) -> PathBuf {
        self.rotated_file.clone().unwrap_or_else(|| {
            let mut p = self.log_file.clone().into_os_string();
            p.push(".1");
            p.into()
        })
    }

    pub fn validate(&self) -> Result<()> {
        for (name, path) in [("database", &self.database), ("log_file", &self.log_file)] {
            if !path.is_absolute() {
                bail!("{name} must be an absolute path, got {}", path.display());
            }
        }
        if let Some(dir) = &self.backup_dir
            && !dir.is_absolute()
        {
            bail!("backup_dir must be an absolute path, got {}", dir.display());
        }
        let a = &self.auth;
        if a.username.trim().is_empty() || a.username.len() > 64 {
            bail!("auth.username must be 1 to 64 characters");
        }
        if a.password_hash.trim().is_empty() {
            bail!(
                "auth.password_hash is empty: run `samba-manager hash-password` and paste the result"
            );
        }
        PasswordHash::new(&a.password_hash).map_err(|e| {
            anyhow::anyhow!("auth.password_hash is not a valid argon2 hash ({e}): run `samba-manager hash-password`")
        })?;
        if a.idle_timeout_minutes == 0 || a.max_session_hours == 0 {
            bail!("session timeouts must be greater than 0");
        }
        Ok(())
    }
}

pub fn hash_password(password: &str) -> Result<String> {
    use argon2::password_hash::PasswordHasher;
    let hash = argon2::Argon2::default()
        .hash_password(password.as_bytes())
        .map_err(|e| anyhow::anyhow!("hashing failed: {e}"))?;
    Ok(hash.to_string())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn test_config(dir: &Path, password: &str) -> Config {
        Config {
            listen: default_listen(),
            database: dir.join("db.sqlite"),
            log_file: dir.join("audit.log"),
            rotated_file: None,
            retention_days: 0,
            backup_dir: None,
            backup_keep: 2,
            auth: AuthConfig {
                username: "admin".into(),
                password_hash: hash_password(password).unwrap(),
                idle_timeout_minutes: 60,
                max_session_hours: 24,
                secure_cookie: false,
                trust_proxy: false,
            },
        }
    }

    #[test]
    fn minimal_file_uses_defaults() {
        let hash = hash_password("pw").unwrap();
        let c: Config = toml::from_str(&format!("[auth]\npassword_hash = '{hash}'\n")).unwrap();
        c.validate().unwrap();
        assert_eq!(c.auth.username, "admin");
        assert_eq!(
            c.rotated_file(),
            PathBuf::from("/var/log/samba/audit.log.1")
        );
    }

    #[test]
    fn rejects_bad_values() {
        let bad = |s: &str| {
            toml::from_str::<Config>(s)
                .map_err(anyhow::Error::from)
                .and_then(|c| c.validate())
        };
        assert!(bad("[auth]\npassword_hash = ''\n").is_err());
        assert!(bad("[auth]\npassword_hash = 'admin'\n").is_err());
        let hash = hash_password("pw").unwrap();
        assert!(
            bad(&format!(
                "database = 'rel.db'\n[auth]\npassword_hash = '{hash}'\n"
            ))
            .is_err()
        );
        assert!(bad(&format!("typo = 1\n[auth]\npassword_hash = '{hash}'\n")).is_err());
    }
}
