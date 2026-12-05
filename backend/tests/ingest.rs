mod common;

use common::{Harness, append, line};

#[tokio::test]
async fn reads_existing_and_new_lines() {
    let mut h = Harness::new().await;
    append(&h.log_path(), &line(1, "mkdirat", "/srv/data/a"));
    h.start_ingest();
    h.wait_for(1).await;
    append(&h.log_path(), &line(2, "mkdirat", "/srv/data/b"));
    h.wait_for(2).await;
}

/// I06: two different events in the same microsecond, and two identical ones,
/// are all kept.
#[tokio::test]
async fn identical_and_same_time_events_are_all_kept() {
    let mut h = Harness::new().await;
    let a = line(1, "renameat", "/srv/data/src|/srv/data/dst-a");
    let b = line(1, "renameat", "/srv/data/src|/srv/data/dst-b");
    append(&h.log_path(), &format!("{a}{b}{a}"));
    h.start_ingest();
    h.wait_for(3).await;
    assert_eq!(
        h.paths().await,
        vec!["/srv/data/dst-a", "/srv/data/dst-b", "/srv/data/dst-a"]
    );
}

/// Restarting does not duplicate anything and picks up lines written while stopped.
#[tokio::test]
async fn restart_resumes_without_duplicates() {
    let mut h = Harness::new().await;
    append(&h.log_path(), &line(1, "unlinkat", "/srv/data/1"));
    h.start_ingest();
    h.wait_for(1).await;
    let (dir, config) = h.stop().await;

    append(&config.log_file, &line(2, "unlinkat", "/srv/data/2"));
    let mut h = Harness::with(dir, config).await;
    h.start_ingest();
    h.wait_for(2).await;
    h.stays_at(2).await;
}

/// A partial line is not stored until it is complete.
#[tokio::test]
async fn partial_line_waits_for_newline() {
    let mut h = Harness::new().await;
    let l = line(1, "mkdirat", "/srv/data/x");
    let (first, rest) = l.split_at(20);
    append(&h.log_path(), first);
    h.start_ingest();
    h.stays_at(0).await;
    append(&h.log_path(), rest);
    h.wait_for(1).await;
}

/// I14: the log is rotated while the service is stopped. Lines written to the
/// old file before rotation are still imported.
#[tokio::test]
async fn rotation_during_downtime_loses_nothing() {
    let mut h = Harness::new().await;
    let log = h.log_path();
    append(&log, &line(1, "mkdirat", "/srv/data/before-stop"));
    h.start_ingest();
    h.wait_for(1).await;
    let (dir, config) = h.stop().await;

    append(&log, &line(2, "mkdirat", "/srv/data/written-while-stopped"));
    std::fs::rename(&log, config.rotated_file()).unwrap();
    append(&log, &line(3, "mkdirat", "/srv/data/new-file"));

    let mut h = Harness::with(dir, config).await;
    h.start_ingest();
    h.wait_for(3).await;
    assert_eq!(
        h.paths().await,
        vec![
            "/srv/data/before-stop",
            "/srv/data/written-while-stopped",
            "/srv/data/new-file"
        ]
    );
}

/// Live rotation: lines written to the old file just after the rename (before
/// rsyslog reopens) are still read, then the new file is followed.
#[tokio::test]
async fn live_rotation_drains_old_file() {
    let mut h = Harness::new().await;
    let log = h.log_path();
    let rotated = h.config.rotated_file();
    append(&log, &line(1, "mkdirat", "/srv/data/1"));
    h.start_ingest();
    h.wait_for(1).await;

    std::fs::rename(&log, &rotated).unwrap();
    append(&rotated, &line(2, "mkdirat", "/srv/data/late-in-old"));
    append(&log, &line(3, "mkdirat", "/srv/data/in-new"));
    h.wait_for(3).await;
    append(&log, &line(4, "mkdirat", "/srv/data/in-new-2"));
    h.wait_for(4).await;
    h.stays_at(4).await;
}

/// copytruncate-style truncation: the file is read again from the start.
#[tokio::test]
async fn truncation_restarts_from_beginning() {
    let mut h = Harness::new().await;
    let log = h.log_path();
    append(&log, &line(1, "mkdirat", "/srv/data/1"));
    append(&log, &line(2, "mkdirat", "/srv/data/2"));
    h.start_ingest();
    h.wait_for(2).await;

    std::fs::write(&log, "").unwrap();
    append(&log, &line(3, "mkdirat", "/srv/data/3"));
    h.wait_for(3).await;
    h.stays_at(3).await;
}

/// I12: invalid UTF-8 and garbage do not stop the follower.
#[tokio::test]
async fn bad_input_does_not_stop_ingest() {
    let mut h = Harness::new().await;
    let log = h.log_path();
    std::fs::write(
        &log,
        b"2026-12-05T10:00:00Z [SMB AUDIT] u|1.2.3.4|pc|s|unlinkat|ok|/srv/\xff\n",
    )
    .unwrap();
    append(&log, "this is not an audit line\n");
    append(&log, &"x".repeat(100_000));
    append(&log, "\n");
    append(&log, &line(9, "mkdirat", "/srv/data/after-garbage"));
    h.start_ingest();
    h.wait_for(2).await;
    assert_eq!(h.count_rejected().await, 2);
    assert_eq!(h.state.ingest.read().unwrap().state, "following");
}

/// The log file not existing yet is a waiting state, not a crash.
#[tokio::test]
async fn waits_for_missing_log_file() {
    let mut h = Harness::new().await;
    h.start_ingest();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(h.state.ingest.read().unwrap().state, "waiting");
    append(&h.log_path(), &line(1, "mkdirat", "/srv/data/1"));
    h.wait_for(1).await;
}

/// Events are broadcast to live subscribers after they are stored.
#[tokio::test]
async fn new_events_are_broadcast() {
    let mut h = Harness::new().await;
    let mut rx = h.state.events.subscribe();
    h.start_ingest();
    append(&h.log_path(), &line(1, "mkdirat", "/srv/data/live"));
    let e = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(e.path.as_deref(), Some("/srv/data/live"));
}
