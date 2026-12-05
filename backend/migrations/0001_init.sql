-- Events read from the audit log. (src_file, src_offset) is the position of
-- the line in the log: src_file is a generation number that changes whenever
-- the follower moves to a new file (rotation, truncation).
CREATE TABLE events (
    id          INTEGER PRIMARY KEY,
    src_file    INTEGER NOT NULL,
    src_offset  INTEGER NOT NULL,
    ts_us       INTEGER NOT NULL,
    user        TEXT    NOT NULL,
    client_ip   TEXT    NOT NULL,
    client_name TEXT    NOT NULL,
    share       TEXT    NOT NULL,
    op          TEXT    NOT NULL,
    success     INTEGER NOT NULL CHECK (success IN (0, 1)),
    fail_reason TEXT,
    access_mask INTEGER,
    path        TEXT,
    path2       TEXT,
    extra       TEXT    NOT NULL DEFAULT '[]',
    raw         TEXT    NOT NULL,
    UNIQUE (src_file, src_offset)
);

CREATE INDEX events_ts ON events (ts_us);
CREATE INDEX events_share ON events (share, id);
CREATE INDEX events_user ON events (user, id);
CREATE INDEX events_client_ip ON events (client_ip, id);
CREATE INDEX events_client_name ON events (client_name, id);
CREATE INDEX events_op ON events (op, id);

-- Substring search over paths.
CREATE VIRTUAL TABLE events_fts USING fts5 (
    path, path2,
    content = 'events', content_rowid = 'id', tokenize = 'trigram'
);
CREATE TRIGGER events_ai AFTER INSERT ON events BEGIN
    INSERT INTO events_fts (rowid, path, path2) VALUES (new.id, new.path, new.path2);
END;
CREATE TRIGGER events_ad AFTER DELETE ON events BEGIN
    INSERT INTO events_fts (events_fts, rowid, path, path2) VALUES ('delete', old.id, old.path, old.path2);
END;

-- Lines that could not be parsed, kept for inspection.
CREATE TABLE rejected (
    id          INTEGER PRIMARY KEY,
    received_us INTEGER NOT NULL,
    src_file    INTEGER NOT NULL,
    src_offset  INTEGER NOT NULL,
    reason      TEXT    NOT NULL,
    raw         TEXT    NOT NULL,
    UNIQUE (src_file, src_offset)
);

-- Single row: where the follower is in the log.
CREATE TABLE ingest_state (
    id          INTEGER PRIMARY KEY CHECK (id = 1),
    generation  INTEGER NOT NULL,
    dev         INTEGER NOT NULL,
    inode       INTEGER NOT NULL,
    fingerprint TEXT,
    offset      INTEGER NOT NULL,
    updated_us  INTEGER NOT NULL
);

CREATE TABLE sessions (
    token_hash     TEXT    PRIMARY KEY,
    created_us     INTEGER NOT NULL,
    last_seen_us   INTEGER NOT NULL,
    client_ip      TEXT,
    credential_tag TEXT    NOT NULL
);
