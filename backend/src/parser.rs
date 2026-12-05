//! Parser for Samba `vfs_full_audit` lines written by rsyslog.
//!
//! Expected line, as produced by the rsyslog template shipped in `deploy/`:
//!
//! ```text
//! 2026-12-05T23:48:37.929470+01:00 [SMB AUDIT] user|ip|machine|share|op|ok|arg|arg...
//! ```
//!
//! The part before `op` comes from `full_audit:prefix`. The result is `ok`,
//! `fail` or `fail (reason)`. The arguments depend on the operation; see
//! `vfs_full_audit.c` in Samba. Unknown operations are kept with their raw
//! arguments instead of being rejected.

use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

pub const MARKER: &str = "[SMB AUDIT] ";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParsedLine {
    /// Microseconds since the Unix epoch, UTC.
    pub ts_us: i64,
    pub user: String,
    pub client_ip: String,
    pub client_name: String,
    pub share: String,
    pub op: String,
    pub success: bool,
    pub fail_reason: Option<String>,
    pub access_mask: Option<u32>,
    pub path: Option<String>,
    pub path2: Option<String>,
    pub extra: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("missing timestamp")]
    MissingTimestamp,
    #[error("invalid timestamp: {0}")]
    InvalidTimestamp(String),
    #[error("missing [SMB AUDIT] marker")]
    MissingMarker,
    #[error("expected at least 6 fields separated by '|', found {0}")]
    TooFewFields(usize),
    #[error("empty operation name")]
    EmptyOperation,
    #[error("invalid result field: {0}")]
    InvalidResult(String),
    #[error("invalid access mask: {0}")]
    InvalidAccessMask(String),
}

/// Operations whose arguments are exactly one path. Any `|` belongs to the path.
const SINGLE_PATH_OPS: &[&str] = &[
    "chdir",
    "close",
    "closedir",
    "connectpath",
    "disk_free",
    "fchmod",
    "fchown",
    "fcntl",
    "fdopendir",
    "fget_dos_attributes",
    "fget_nt_acl",
    "fset_dos_attributes",
    "fset_nt_acl",
    "flistxattr",
    "fstat",
    "fsync_send",
    "fsync_recv",
    "ftruncate",
    "get_quota",
    "getlock",
    "getwd",
    "lstat",
    "mkdirat",
    "pread_send",
    "pread_recv",
    "pwrite_send",
    "pwrite_recv",
    "realpath",
    "stat",
    "sys_acl_get_fd",
    "unlinkat",
];

/// Operations with two paths: source and destination.
const TWO_PATH_OPS: &[&str] = &["renameat", "linkat", "symlinkat"];

pub fn parse_line(line: &str) -> Result<ParsedLine, ParseError> {
    let line = line.trim_end_matches(['\r', '\n']);

    let (ts, rest) = line.split_once(' ').ok_or(ParseError::MissingTimestamp)?;
    let ts_us = parse_timestamp(ts)?;

    let rest = rest.trim_start_matches(' ');
    let body = rest.strip_prefix(MARKER).ok_or(ParseError::MissingMarker)?;

    let fields: Vec<&str> = body.split('|').collect();
    if fields.len() < 6 {
        return Err(ParseError::TooFewFields(fields.len()));
    }

    let op = fields[4].to_owned();
    if op.is_empty() {
        return Err(ParseError::EmptyOperation);
    }
    let (success, fail_reason) = parse_result(fields[5])?;
    let args = &fields[6..];

    let mut parsed = ParsedLine {
        ts_us,
        user: fields[0].to_owned(),
        client_ip: fields[1].to_owned(),
        client_name: fields[2].to_owned(),
        share: fields[3].to_owned(),
        op,
        success,
        fail_reason,
        access_mask: None,
        path: None,
        path2: None,
        extra: Vec::new(),
    };
    parse_args(&mut parsed, args)?;
    Ok(parsed)
}

fn parse_timestamp(ts: &str) -> Result<i64, ParseError> {
    if ts.is_empty() {
        return Err(ParseError::MissingTimestamp);
    }
    let dt = OffsetDateTime::parse(ts, &Rfc3339)
        .map_err(|e| ParseError::InvalidTimestamp(format!("{ts}: {e}")))?;
    let us = dt.unix_timestamp_nanos() / 1_000;
    i64::try_from(us).map_err(|_| ParseError::InvalidTimestamp(ts.to_owned()))
}

fn parse_result(field: &str) -> Result<(bool, Option<String>), ParseError> {
    match field {
        "ok" => Ok((true, None)),
        "fail" => Ok((false, None)),
        _ => {
            let reason = field
                .strip_prefix("fail (")
                .and_then(|r| r.strip_suffix(')'))
                .ok_or_else(|| ParseError::InvalidResult(field.to_owned()))?;
            Ok((false, Some(reason.to_owned())))
        }
    }
}

fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

fn parse_args(p: &mut ParsedLine, args: &[&str]) -> Result<(), ParseError> {
    // A single empty argument means "no arguments" (e.g. `readdir|ok|`).
    let args: &[&str] = if args == [""] { &[] } else { args };
    let op = p.op.as_str();

    match op {
        // connect|ok|service
        "connect" | "disconnect" => {
            p.extra = args.iter().map(|s| (*s).to_owned()).collect();
        }
        // create_file|ok|0x80|dir|create|/path
        "create_file" if args.len() >= 4 => {
            p.access_mask = Some(parse_mask(args[0])?);
            p.extra = vec![args[1].to_owned(), args[2].to_owned()];
            p.path = non_empty(&args[3..].join("|"));
        }
        // openat|ok|r|/path
        "openat" if args.len() >= 2 => {
            p.extra = vec![args[0].to_owned()];
            p.path = non_empty(&args[1..].join("|"));
        }
        _ if TWO_PATH_OPS.contains(&op) && !args.is_empty() => {
            let joined = args.join("|");
            // Both paths are absolute; split at the first "|/" boundary so a
            // '|' inside the source path is only ambiguous if followed by '/'.
            match joined.find("|/") {
                Some(i) => {
                    p.path = non_empty(&joined[..i]);
                    p.path2 = non_empty(&joined[i + 1..]);
                }
                None => p.path = non_empty(&joined),
            }
        }
        _ if SINGLE_PATH_OPS.contains(&op) => {
            p.path = non_empty(&args.join("|"));
        }
        // Everything else: a leading absolute path is the path, the rest is extra.
        _ => match args.split_first() {
            Some((first, rest)) if first.starts_with('/') => {
                p.path = Some((*first).to_owned());
                p.extra = rest.iter().map(|s| (*s).to_owned()).collect();
            }
            _ => p.extra = args.iter().map(|s| (*s).to_owned()).collect(),
        },
    }
    Ok(())
}

fn parse_mask(s: &str) -> Result<u32, ParseError> {
    let hex = s
        .strip_prefix("0x")
        .ok_or_else(|| ParseError::InvalidAccessMask(s.to_owned()))?;
    u32::from_str_radix(hex, 16).map_err(|_| ParseError::InvalidAccessMask(s.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str =
        "2026-12-05T23:48:37.929470+01:00 [SMB AUDIT] ana.garcia-x|127.0.0.1|debian|corpus|";

    fn parse(rest: &str) -> ParsedLine {
        parse_line(&format!("{P}{rest}")).unwrap_or_else(|e| panic!("{rest}: {e}"))
    }

    #[test]
    fn prefix_fields_and_timestamp() {
        let p = parse("connect|ok|corpus");
        assert_eq!(p.user, "ana.garcia-x");
        assert_eq!(p.client_ip, "127.0.0.1");
        assert_eq!(p.client_name, "debian");
        assert_eq!(p.share, "corpus");
        assert_eq!(p.op, "connect");
        assert!(p.success);
        assert_eq!(p.path, None);
        assert_eq!(p.extra, vec!["corpus"]);
        // 22:48:37.929470 UTC
        assert_eq!(p.ts_us, 1_796_510_917_929_470);
    }

    #[test]
    fn microseconds_are_kept() {
        let a = parse("connect|ok|x");
        let b = parse_line(&format!("{}connect|ok|x", P.replace(".929470", ".929471"))).unwrap();
        assert_eq!(b.ts_us - a.ts_us, 1);
    }

    #[test]
    fn create_file_with_high_bit_mask() {
        let p =
            parse("create_file|fail (No such file or directory)|0x80000000|file|open|/srv/a|b.txt");
        assert!(!p.success);
        assert_eq!(p.fail_reason.as_deref(), Some("No such file or directory"));
        assert_eq!(p.access_mask, Some(0x8000_0000));
        assert_eq!(p.extra, vec!["file", "open"]);
        assert_eq!(p.path.as_deref(), Some("/srv/a|b.txt"));
    }

    #[test]
    fn renameat_two_paths() {
        let p = parse("renameat|ok|/srv/corpus/dir one/a file.txt|/srv/corpus/dir one/b.txt");
        assert_eq!(p.path.as_deref(), Some("/srv/corpus/dir one/a file.txt"));
        assert_eq!(p.path2.as_deref(), Some("/srv/corpus/dir one/b.txt"));
    }

    #[test]
    fn renameat_with_pipe_in_source() {
        let p = parse("renameat|ok|/srv/a|b|/srv/c");
        assert_eq!(p.path.as_deref(), Some("/srv/a|b"));
        assert_eq!(p.path2.as_deref(), Some("/srv/c"));
    }

    #[test]
    fn openat_mode_and_path() {
        let p = parse("openat|fail (No such file or directory)|r|/srv/corpus/dir");
        assert_eq!(p.extra, vec!["r"]);
        assert_eq!(p.path.as_deref(), Some("/srv/corpus/dir"));
    }

    #[test]
    fn empty_args() {
        let p = parse("readdir|ok|");
        assert_eq!(p.path, None);
        assert!(p.extra.is_empty());
    }

    #[test]
    fn unicode_path() {
        let p = parse("unlinkat|ok|/srv/corpus/ñandú é.txt");
        assert_eq!(p.path.as_deref(), Some("/srv/corpus/ñandú é.txt"));
    }

    #[test]
    fn unknown_op_with_path_and_extras() {
        let p = parse("fgetxattr|fail (Permission denied)|/srv/corpus/readonly.txt|user.DOSATTRIB");
        assert_eq!(p.path.as_deref(), Some("/srv/corpus/readonly.txt"));
        assert_eq!(p.extra, vec!["user.DOSATTRIB"]);
    }

    #[test]
    fn domain_user_and_ipv6() {
        let line = "2026-12-05T23:48:37Z [SMB AUDIT] CORP\\first.last|fe80::1|pc-01|data|mkdirat|ok|/srv/data/x";
        let p = parse_line(line).unwrap();
        assert_eq!(p.user, "CORP\\first.last");
        assert_eq!(p.client_ip, "fe80::1");
        assert_eq!(p.path.as_deref(), Some("/srv/data/x"));
    }

    #[test]
    fn plain_fail_without_reason() {
        let p = parse("unlinkat|fail|/srv/x");
        assert!(!p.success);
        assert_eq!(p.fail_reason, None);
    }

    #[test]
    fn rejects_garbage() {
        assert!(matches!(parse_line(""), Err(ParseError::MissingTimestamp)));
        assert!(matches!(
            parse_line("nope"),
            Err(ParseError::MissingTimestamp)
        ));
        assert!(matches!(
            parse_line("2026-13-45T00:00:00Z [SMB AUDIT] a|b|c|d|e|ok"),
            Err(ParseError::InvalidTimestamp(_))
        ));
        assert!(matches!(
            parse_line("2026-12-05T00:00:00Z hello world"),
            Err(ParseError::MissingMarker)
        ));
        assert!(matches!(
            parse_line("2026-12-05T00:00:00Z [SMB AUDIT] a|b|c"),
            Err(ParseError::TooFewFields(3))
        ));
        assert!(matches!(
            parse_line("2026-12-05T00:00:00Z [SMB AUDIT] a|b|c|d|op|maybe"),
            Err(ParseError::InvalidResult(_))
        ));
        assert!(matches!(
            parse_line("2026-12-05T00:00:00Z [SMB AUDIT] a|b|c|d|create_file|ok|zz|file|open|/x"),
            Err(ParseError::InvalidAccessMask(_))
        ));
    }

    /// Every line of the real corpora must parse.
    #[test]
    fn real_corpora_parse() {
        for (name, corpus) in [
            (
                "samba-4.22",
                include_str!("../tests/corpus/samba-4.22-full.log"),
            ),
            (
                "legacy-sample",
                include_str!("../tests/corpus/legacy-sample.log"),
            ),
        ] {
            let mut n = 0;
            for line in corpus.lines().filter(|l| !l.is_empty()) {
                parse_line(line).unwrap_or_else(|e| panic!("{name}: {e}\n{line}"));
                n += 1;
            }
            assert!(n > 0, "{name} is empty");
        }
    }
}
