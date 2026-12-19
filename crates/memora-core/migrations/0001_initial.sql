-- Memora schema v1.
-- Text lives in the database; image bytes live in assets/.
-- search_body / search_meta hold search_key()-normalized copies indexed by FTS5.

CREATE TABLE clips (
    id            INTEGER PRIMARY KEY AUTOINCREMENT, -- AUTOINCREMENT: ids are never reused (undo restores by id)
    kind          TEXT    NOT NULL CHECK (kind IN ('text', 'image')),
    content_text  TEXT,
    title         TEXT,
    content_hash  TEXT    NOT NULL UNIQUE,
    source_app    TEXT    NOT NULL DEFAULT '',
    is_pinned     INTEGER NOT NULL DEFAULT 0,
    byte_size     INTEGER NOT NULL,
    created_at    INTEGER NOT NULL,  -- ms since Unix epoch
    updated_at    INTEGER NOT NULL,
    last_used_at  INTEGER NOT NULL,
    search_body   TEXT    NOT NULL DEFAULT '',
    search_meta   TEXT    NOT NULL DEFAULT ''
);
CREATE INDEX clips_by_recency ON clips (last_used_at DESC);
CREATE INDEX clips_unpinned_oldest ON clips (is_pinned, last_used_at);

CREATE TABLE clip_assets (
    clip_id     INTEGER PRIMARY KEY REFERENCES clips (id) ON DELETE CASCADE,
    file_name   TEXT    NOT NULL,
    thumb_name  TEXT,
    mime_type   TEXT    NOT NULL,
    file_size   INTEGER NOT NULL,
    width       INTEGER,
    height      INTEGER
);

CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE VIRTUAL TABLE clips_fts USING fts5 (
    search_body, search_meta,
    content = 'clips', content_rowid = 'id',
    tokenize = 'trigram'
);

CREATE TRIGGER clips_ai AFTER INSERT ON clips BEGIN
    INSERT INTO clips_fts (rowid, search_body, search_meta)
    VALUES (new.id, new.search_body, new.search_meta);
END;
CREATE TRIGGER clips_ad AFTER DELETE ON clips BEGIN
    INSERT INTO clips_fts (clips_fts, rowid, search_body, search_meta)
    VALUES ('delete', old.id, old.search_body, old.search_meta);
END;
CREATE TRIGGER clips_au AFTER UPDATE OF search_body, search_meta ON clips BEGIN
    INSERT INTO clips_fts (clips_fts, rowid, search_body, search_meta)
    VALUES ('delete', old.id, old.search_body, old.search_meta);
    INSERT INTO clips_fts (rowid, search_body, search_meta)
    VALUES (new.id, new.search_body, new.search_meta);
END;
