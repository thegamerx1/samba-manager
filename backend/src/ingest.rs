//! Follows the audit log and stores every line exactly once.
//!
//! The position in the log (generation, byte offset) is committed in the same
//! transaction as the lines before it, so a restart resumes exactly where the
//! last commit ended. A new generation starts whenever the follower moves to a
//! different file (rotation) or the file is truncated.

use std::io::{ErrorKind, SeekFrom};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::{broadcast, watch};

use crate::parser::parse_line;
use crate::store::{self, Event, IngestState, Line};

pub const MAX_LINE: usize = 64 * 1024;
const CHUNK: usize = 64 * 1024;
const BATCH_LINES: usize = 1000;
const POLL: Duration = Duration::from_millis(250);
/// After rotation, keep reading the old file until it has been quiet this long.
const ROTATION_GRACE: Duration = Duration::from_secs(2);
const FINGERPRINT_BYTES: usize = 1024;

#[derive(Debug, Clone, Serialize)]
pub struct IngestStatus {
    /// `starting`, `following`, `waiting` (log file missing) or `error`.
    pub state: &'static str,
    pub message: Option<String>,
    pub log_file: String,
    pub offset: u64,
    pub file_size: u64,
    pub last_event_us: Option<i64>,
    pub updated_us: i64,
}

pub type SharedStatus = Arc<RwLock<IngestStatus>>;

pub fn new_status(log_file: &Path) -> SharedStatus {
    Arc::new(RwLock::new(IngestStatus {
        state: "starting",
        message: None,
        log_file: log_file.display().to_string(),
        offset: 0,
        file_size: 0,
        last_event_us: None,
        updated_us: store::now_us(),
    }))
}

pub struct Follower {
    pub pool: SqlitePool,
    pub log_file: PathBuf,
    pub rotated_file: PathBuf,
    pub events: broadcast::Sender<Arc<Event>>,
    pub status: SharedStatus,
}

/// Runs the follower until shutdown, restarting it with backoff on errors.
pub async fn supervise(f: Follower, mut shutdown: watch::Receiver<bool>) {
    let mut backoff = Duration::from_secs(1);
    loop {
        match f.run(&mut shutdown).await {
            Ok(()) => return,
            Err(e) => {
                tracing::error!("ingest failed, restarting in {backoff:?}: {e:#}");
                f.set_status("error", Some(format!("{e:#}")));
            }
        }
        if sleep_or_shutdown(backoff, &mut shutdown).await {
            return;
        }
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

/// Sleeps; returns true if shutdown was requested.
async fn sleep_or_shutdown(d: Duration, shutdown: &mut watch::Receiver<bool>) -> bool {
    if *shutdown.borrow() {
        return true;
    }
    tokio::select! {
        _ = tokio::time::sleep(d) => *shutdown.borrow(),
        _ = shutdown.changed() => true,
    }
}

struct FileId {
    dev: u64,
    inode: u64,
    len: u64,
}

fn file_id(meta: &std::fs::Metadata) -> FileId {
    FileId {
        dev: meta.dev(),
        inode: meta.ino(),
        len: meta.len(),
    }
}

/// Hash of the first line (or first 1 KiB), used to tell a reused inode apart.
fn fingerprint(file: &std::fs::File) -> std::io::Result<Option<String>> {
    let mut buf = vec![0u8; FINGERPRINT_BYTES];
    let n = file.read_at(&mut buf, 0)?;
    buf.truncate(n);
    let end = match buf.iter().position(|&b| b == b'\n') {
        Some(i) => i,
        None if n == FINGERPRINT_BYTES => n,
        None => return Ok(None),
    };
    Ok(Some(hex::encode(Sha256::digest(&buf[..end]))))
}

fn fingerprint_of_line(bytes: &[u8]) -> String {
    let end = bytes.len().min(FINGERPRINT_BYTES);
    hex::encode(Sha256::digest(&bytes[..end]))
}

/// Is `file` (with `id` and `fp`) the same file the state refers to?
fn same_file(s: &IngestState, id: &FileId, fp: &Option<String>) -> bool {
    s.dev == id.dev
        && s.inode == id.inode
        && match (&s.fingerprint, fp) {
            (None, _) => true,
            (Some(a), Some(b)) => a == b,
            (Some(_), None) => false,
        }
}

enum FollowEnd {
    Shutdown,
    Rotated,
    Truncated,
}

impl Follower {
    fn set_status(&self, state: &'static str, message: Option<String>) {
        let mut s = self.status.write().unwrap();
        s.state = state;
        s.message = message;
        s.updated_us = store::now_us();
    }

    async fn run(&self, shutdown: &mut watch::Receiver<bool>) -> Result<()> {
        let mut state = store::load_state(&self.pool).await?;
        loop {
            let std_file = match std::fs::File::open(&self.log_file) {
                Ok(f) => f,
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    self.set_status("waiting", Some("log file does not exist yet".into()));
                    if sleep_or_shutdown(Duration::from_secs(1), shutdown).await {
                        return Ok(());
                    }
                    continue;
                }
                Err(e) => {
                    return Err(e)
                        .with_context(|| format!("cannot open {}", self.log_file.display()));
                }
            };
            let id = file_id(&std_file.metadata()?);
            let fp = fingerprint(&std_file)?;

            let next = match state.take() {
                Some(s) if same_file(&s, &id, &fp) => {
                    if id.len < s.offset {
                        tracing::warn!("log file was truncated, reading it from the start");
                        new_generation(Some(&s), &id)
                    } else {
                        s
                    }
                }
                Some(s) => {
                    self.finish_rotated(&s).await?;
                    new_generation(Some(&s), &id)
                }
                None => new_generation(None, &id),
            };
            let mut conn = self.pool.acquire().await?;
            store::save_state(&mut conn, &next).await?;
            drop(conn);

            let mut cur = next;
            let end = self
                .follow(File::from_std(std_file), &mut cur, shutdown)
                .await?;
            match end {
                FollowEnd::Shutdown => return Ok(()),
                FollowEnd::Rotated => tracing::info!("log file rotated"),
                FollowEnd::Truncated => {
                    tracing::warn!("log file was truncated, reading it from the start");
                    cur = new_generation(
                        Some(&cur),
                        &FileId {
                            dev: cur.dev,
                            inode: cur.inode,
                            len: 0,
                        },
                    );
                    let mut conn = self.pool.acquire().await?;
                    store::save_state(&mut conn, &cur).await?;
                }
            }
            state = Some(cur);
        }
    }

    /// The file we were reading is no longer at `log_file`. If it is the
    /// rotated file, read what is left of it before moving on.
    async fn finish_rotated(&self, s: &IngestState) -> Result<()> {
        let rotated = match std::fs::File::open(&self.rotated_file) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                tracing::warn!(
                    "previous log file is gone and {} does not exist: lines written after offset {} of it may be missing",
                    self.rotated_file.display(),
                    s.offset
                );
                return Ok(());
            }
            Err(e) => return Err(e).context("cannot open rotated log file"),
        };
        let id = file_id(&rotated.metadata()?);
        let fp = fingerprint(&rotated)?;
        if !same_file(s, &id, &fp) {
            tracing::warn!(
                "previous log file not found at {}: lines written after offset {} of it may be missing",
                self.rotated_file.display(),
                s.offset
            );
            return Ok(());
        }
        tracing::info!("finishing rotated log file {}", self.rotated_file.display());
        let mut st = s.clone();
        let mut reader = LineReader::new(st.offset);
        let mut file = File::from_std(rotated);
        file.seek(SeekFrom::Start(st.offset)).await?;
        let mut chunk = vec![0u8; CHUNK];
        loop {
            let n = file.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            reader.push(&chunk[..n]);
            if reader.lines.len() >= BATCH_LINES {
                self.commit(&mut st, &mut reader).await?;
            }
        }
        reader.flush_partial();
        self.commit(&mut st, &mut reader).await?;
        Ok(())
    }

    async fn follow(
        &self,
        mut file: File,
        st: &mut IngestState,
        shutdown: &mut watch::Receiver<bool>,
    ) -> Result<FollowEnd> {
        file.seek(SeekFrom::Start(st.offset)).await?;
        let mut reader = LineReader::new(st.offset);
        let mut chunk = vec![0u8; CHUNK];
        let mut rotated_at: Option<Instant> = None;
        self.set_status("following", None);

        loop {
            let n = file.read(&mut chunk).await?;
            if n > 0 {
                reader.push(&chunk[..n]);
                if rotated_at.is_some() {
                    rotated_at = Some(Instant::now());
                }
                if reader.lines.len() >= BATCH_LINES {
                    self.commit(st, &mut reader).await?;
                }
                continue;
            }

            // End of file: store what we have, then wait for more.
            self.commit(st, &mut reader).await?;

            if let Some(t) = rotated_at
                && t.elapsed() >= ROTATION_GRACE
            {
                reader.flush_partial();
                self.commit(st, &mut reader).await?;
                return Ok(FollowEnd::Rotated);
            }

            match std::fs::metadata(&self.log_file) {
                Ok(meta) => {
                    let id = file_id(&meta);
                    if id.dev != st.dev || id.inode != st.inode {
                        rotated_at.get_or_insert_with(Instant::now);
                    } else if id.len < reader.offset {
                        return Ok(FollowEnd::Truncated);
                    } else {
                        let mut s = self.status.write().unwrap();
                        s.file_size = id.len;
                        s.offset = reader.offset;
                    }
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    // Moved away and not recreated yet: keep reading the old file.
                }
                Err(e) => return Err(e).context("cannot stat log file"),
            }

            if sleep_or_shutdown(POLL, shutdown).await {
                return Ok(FollowEnd::Shutdown);
            }
        }
    }

    async fn commit(&self, st: &mut IngestState, reader: &mut LineReader) -> Result<()> {
        if reader.lines.is_empty() && reader.offset == st.offset {
            return Ok(());
        }
        if st.fingerprint.is_none() {
            st.fingerprint = reader.first_line_fp.clone();
        }
        let lines = std::mem::take(&mut reader.lines);
        let new_state = IngestState {
            offset: reader.offset,
            ..st.clone()
        };
        let events = store::commit_batch(&self.pool, &new_state, &lines).await?;
        *st = new_state;
        {
            let mut s = self.status.write().unwrap();
            s.offset = st.offset;
            s.file_size = s.file_size.max(st.offset);
            if let Some(e) = events.last() {
                s.last_event_us = Some(e.ts_us);
            }
            s.updated_us = store::now_us();
        }
        for e in events {
            // No receivers is fine.
            let _ = self.events.send(Arc::new(e));
        }
        Ok(())
    }
}

fn new_generation(prev: Option<&IngestState>, id: &FileId) -> IngestState {
    IngestState {
        generation: prev.map_or(1, |s| s.generation + 1),
        dev: id.dev,
        inode: id.inode,
        fingerprint: None,
        offset: 0,
    }
}

/// Splits bytes into lines, tracking byte offsets.
struct LineReader {
    buf: Vec<u8>,
    /// Offset of `buf[0]` in the file. Everything before it is consumed.
    offset: u64,
    discarding: bool,
    lines: Vec<Line>,
    first_line_fp: Option<String>,
}

impl LineReader {
    fn new(offset: u64) -> Self {
        LineReader {
            buf: Vec::new(),
            offset,
            discarding: false,
            lines: Vec::new(),
            first_line_fp: None,
        }
    }

    fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
        let mut start = 0;
        while let Some(i) = self.buf[start..].iter().position(|&b| b == b'\n') {
            let end = start + i;
            let line_offset = self.offset + start as u64;
            if self.discarding {
                self.discarding = false;
            } else {
                self.emit(line_offset, start, end);
            }
            start = end + 1;
        }
        self.buf.drain(..start);
        self.offset += start as u64;

        if self.buf.len() > MAX_LINE {
            if !self.discarding {
                let preview = String::from_utf8_lossy(&self.buf[..1024]).into_owned();
                self.lines.push(Line::Rejected {
                    offset: self.offset,
                    reason: format!("line longer than {} KiB", MAX_LINE / 1024),
                    raw: preview,
                });
                self.discarding = true;
            }
            self.offset += self.buf.len() as u64;
            self.buf.clear();
        }
    }

    /// Treat an unterminated last line as complete (used for finished files).
    fn flush_partial(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        if !self.discarding {
            self.emit(self.offset, 0, self.buf.len());
        }
        self.discarding = false;
        self.offset += self.buf.len() as u64;
        self.buf.clear();
    }

    fn emit(&mut self, offset: u64, start: usize, end: usize) {
        let bytes = &self.buf[start..end];
        if offset == 0 {
            self.first_line_fp = Some(fingerprint_of_line(bytes));
        }
        let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return;
        }
        // Invalid UTF-8 is replaced, not rejected: the event is still evidence.
        let raw = String::from_utf8_lossy(bytes).into_owned();
        self.lines.push(match parse_line(&raw) {
            Ok(parsed) if is_lookup_noise(&parsed) => return,
            Ok(parsed) => Line::Parsed {
                offset,
                parsed: Box::new(parsed),
                raw,
            },
            Err(e) => Line::Rejected {
                offset,
                reason: e.to_string(),
                raw,
            },
        });
    }
}

/// `openat` failures are audited to catch "Permission denied" while Samba
/// resolves a path, but Samba also checks that every new file does not exist
/// yet, which logs one "No such file or directory" failure per created file.
/// Those carry no information and would double the event count, so they are
/// not stored.
fn is_lookup_noise(p: &crate::parser::ParsedLine) -> bool {
    p.op == "openat" && !p.success && p.fail_reason.as_deref() == Some("No such file or directory")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_reader_offsets_and_partial_lines() {
        let mut r = LineReader::new(0);
        r.push(b"a\nbc");
        assert_eq!(r.offset, 2);
        r.push(b"d\n\n");
        assert_eq!(r.offset, 7);
        let offsets: Vec<u64> = r
            .lines
            .iter()
            .map(|l| match l {
                Line::Parsed { offset, .. } | Line::Rejected { offset, .. } => *offset,
            })
            .collect();
        assert_eq!(offsets, vec![0, 2]);
    }

    #[test]
    fn line_reader_rejects_huge_line_and_recovers() {
        let mut r = LineReader::new(0);
        r.push(&vec![b'x'; MAX_LINE + 10]);
        r.push(&[b'x'; 100]);
        r.push(b"\nnext\n");
        assert_eq!(r.lines.len(), 2);
        assert!(
            matches!(&r.lines[0], Line::Rejected { offset: 0, reason, .. } if reason.contains("longer"))
        );
        assert!(
            matches!(&r.lines[1], Line::Rejected { offset, .. } if *offset == (MAX_LINE + 111) as u64)
        );
    }

    #[test]
    fn line_reader_invalid_utf8_is_kept() {
        let mut r = LineReader::new(0);
        r.push(b"2026-12-05T00:00:00Z [SMB AUDIT] u|1.2.3.4|pc|s|unlinkat|ok|/srv/\xff.txt\n");
        match &r.lines[0] {
            Line::Parsed { parsed, .. } => {
                assert_eq!(parsed.path.as_deref(), Some("/srv/\u{fffd}.txt"))
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn openat_not_found_is_skipped_but_denied_is_kept() {
        let mut r = LineReader::new(0);
        let p = "2026-12-05T00:00:00Z [SMB AUDIT] u|1.2.3.4|pc|s|openat|";
        let data = format!(
            "{p}fail (No such file or directory)|r|/srv/new.txt\n{p}fail (Permission denied)|r|/srv/locked/x\n"
        );
        r.push(data.as_bytes());
        assert_eq!(r.lines.len(), 1);
        assert!(
            matches!(&r.lines[0], Line::Parsed { parsed, .. } if parsed.fail_reason.as_deref() == Some("Permission denied"))
        );
        // The skipped line still moves the checkpoint forward.
        assert_eq!(r.offset, data.len() as u64);
    }
}
