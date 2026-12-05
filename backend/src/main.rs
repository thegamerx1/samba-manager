use std::io::BufRead;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use tokio::sync::{broadcast, watch};

use samba_manager::api::{self, AppState};
use samba_manager::auth::Auth;
use samba_manager::config::{self, Config};
use samba_manager::{ingest, maintenance, store};

#[derive(Parser)]
#[command(version, about = "Web viewer for Samba full_audit logs")]
struct Cli {
    /// Configuration file.
    #[arg(long, short, env = "SAMBA_MANAGER_CONFIG", default_value = config::DEFAULT_CONFIG_PATH)]
    config: PathBuf,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the web server and the log follower (default).
    Serve,
    /// Read a password from stdin and print its hash for `auth.password_hash`.
    HashPassword,
    /// Validate the configuration file and exit.
    CheckConfig,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command.unwrap_or(Command::Serve) {
        Command::HashPassword => {
            let mut line = String::new();
            std::io::stdin().lock().read_line(&mut line)?;
            let password = line.trim_end_matches(['\r', '\n']);
            if password.chars().count() < 12 {
                bail!("use a password of at least 12 characters");
            }
            println!("{}", config::hash_password(password)?);
            Ok(())
        }
        Command::CheckConfig => {
            Config::load(&cli.config)?;
            println!("{}: ok", cli.config.display());
            Ok(())
        }
        Command::Serve => {
            tracing_subscriber::fmt()
                .with_env_filter(
                    tracing_subscriber::EnvFilter::try_from_default_env()
                        .unwrap_or_else(|_| "info,sqlx=warn,tower_http=warn".into()),
                )
                .without_time() // journald adds timestamps
                .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
                .init();
            let config = Config::load(&cli.config)?;
            tokio::runtime::Runtime::new()?.block_on(serve(config))
        }
    }
}

async fn serve(config: Config) -> Result<()> {
    let pool = store::open(&config.database).await?;
    let auth = Arc::new(Auth::new(config.auth.clone()));
    let (events, _) = broadcast::channel(1024);
    let (revoked, _) = broadcast::channel(64);
    let (shutdown_tx, shutdown) = watch::channel(false);
    let status = ingest::new_status(&config.log_file);

    let follower = ingest::Follower {
        pool: pool.clone(),
        log_file: config.log_file.clone(),
        rotated_file: config.rotated_file(),
        events: events.clone(),
        status: status.clone(),
    };
    let ingest_task = tokio::spawn(ingest::supervise(follower, shutdown.clone()));
    tokio::spawn(maintenance::run(
        pool.clone(),
        config.clone(),
        auth.clone(),
        shutdown.clone(),
    ));

    let state = AppState {
        pool: pool.clone(),
        auth,
        events,
        revoked,
        ingest: status,
        shutdown: shutdown.clone(),
    };
    let app = api::router(state).into_make_service_with_connect_info::<SocketAddr>();
    let listener = tokio::net::TcpListener::bind(config.listen)
        .await
        .with_context(|| format!("cannot listen on {}", config.listen))?;
    tracing::info!(
        "listening on http://{} (log file {})",
        config.listen,
        config.log_file.display()
    );

    let mut on_shutdown = shutdown.clone();
    tokio::spawn(async move {
        wait_for_signal().await;
        tracing::info!("shutting down");
        let _ = shutdown_tx.send(true);
    });
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = on_shutdown.changed().await;
        })
        .await?;

    // Let the follower finish its current batch.
    let _ = tokio::time::timeout(Duration::from_secs(10), ingest_task).await;
    pool.close().await;
    Ok(())
}

async fn wait_for_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("cannot install SIGTERM handler");
    tokio::select! {
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}
